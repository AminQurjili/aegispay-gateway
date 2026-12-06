//! Payment intents (optimistic concurrency + anti-IDOR), payment attempts, and refunds repositories.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor, PgPool, Postgres, QueryBuilder, Transaction};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use domain::connector::CanonicalDeclineCode;
use domain::ids::{MerchantId, PaymentAttemptId, PaymentIntentId, RefundId, VaultTokenId};
use domain::intent::{
    CaptureMethod, CardBrand, CardSummary, Created, HydratedIntent, PaymentIntent,
    PaymentIntentSnapshot, PaymentIntentStatus,
};
use domain::money::{Currency, NonNegativeMinorUnits, PositiveMinorUnits};
use domain::secrets::Redacted;

use crate::error::StorageError;

/// Canonical upstream processor attempt status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentAttemptStatus {
    /// Attempt initiated, awaiting upstream response.
    Pending,
    /// Upstream authorized the hold.
    Authorized,
    /// Upstream captured funds.
    Captured,
    /// Upstream returned a soft decline.
    SoftDeclined,
    /// Upstream returned a hard decline.
    HardDeclined,
    /// Upstream timed out or returned 5xx/malformed payload.
    TimeoutAmbiguous,
    /// Upstream requires 3DS2 cardholder authentication.
    #[serde(rename = "REQUIRES_3DS")]
    Requires3ds,
    /// Upstream authorization was voided.
    Voided,
}

impl PaymentAttemptStatus {
    /// Returns the canonical PostgreSQL `payment_attempt_status` enum string.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Authorized => "AUTHORIZED",
            Self::Captured => "CAPTURED",
            Self::SoftDeclined => "SOFT_DECLINED",
            Self::HardDeclined => "HARD_DECLINED",
            Self::TimeoutAmbiguous => "TIMEOUT_AMBIGUOUS",
            Self::Requires3ds => "REQUIRES_3DS",
            Self::Voided => "VOIDED",
        }
    }
}

impl FromStr for PaymentAttemptStatus {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "PENDING" => Ok(Self::Pending),
            "AUTHORIZED" => Ok(Self::Authorized),
            "CAPTURED" => Ok(Self::Captured),
            "SOFT_DECLINED" => Ok(Self::SoftDeclined),
            "HARD_DECLINED" => Ok(Self::HardDeclined),
            "TIMEOUT_AMBIGUOUS" => Ok(Self::TimeoutAmbiguous),
            "REQUIRES_3DS" => Ok(Self::Requires3ds),
            "VOIDED" => Ok(Self::Voided),
            other => Err(StorageError::InvalidData(format!(
                "unsupported payment_attempt_status: {other}"
            ))),
        }
    }
}

/// Lifecycle status of a persisted refund record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RefundStatus {
    /// Refund created and awaiting upstream confirmation.
    Pending,
    /// Refund confirmed upstream and posted to the ledger.
    Succeeded,
    /// Refund rejected upstream.
    Failed,
}

impl RefundStatus {
    /// Returns the canonical PostgreSQL `refund_status` enum string.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
        }
    }
}

impl FromStr for RefundStatus {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "PENDING" => Ok(Self::Pending),
            "SUCCEEDED" => Ok(Self::Succeeded),
            "FAILED" => Ok(Self::Failed),
            other => Err(StorageError::InvalidData(format!(
                "unsupported refund_status: {other}"
            ))),
        }
    }
}

#[derive(FromRow)]
struct RawPaymentIntentRow {
    id: Uuid,
    merchant_id: Uuid,
    amount_minor: i64,
    authorized_minor: i64,
    captured_minor: i64,
    refunded_minor: i64,
    currency: String,
    capture_method: String,
    status: String,
    client_secret_hash: Option<Vec<u8>>,
    vault_token_id: Option<String>,
    card_bin: Option<String>,
    card_last4: Option<String>,
    card_brand: Option<String>,
    card_exp_month: Option<i16>,
    card_exp_year: Option<i16>,
    customer_email: Option<String>,
    description: Option<String>,
    metadata: serde_json::Value,
    next_action: Option<serde_json::Value>,
    failure_code: Option<String>,
    failure_message: Option<String>,
    version: i64,
    expires_at: OffsetDateTime,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

/// Hydratable persistence representation of a `payment_intents` row.
///
/// Contains ZERO raw PAN or CVV data; `client_secret_hash` is wrapped in [`Redacted`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentIntentRow {
    /// Payment intent ID.
    pub id: PaymentIntentId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Requested minor units (`> 0`).
    pub amount_minor: i64,
    /// Authorized minor units (`>= 0`).
    pub authorized_minor: i64,
    /// Cumulative captured minor units (`>= 0`).
    pub captured_minor: i64,
    /// Cumulative refunded minor units (`>= 0`).
    pub refunded_minor: i64,
    /// ISO 4217 currency.
    pub currency: Currency,
    /// Automatic or manual capture mode.
    pub capture_method: CaptureMethod,
    /// Current lifecycle status.
    pub status: PaymentIntentStatus,
    /// SHA-256 hash of the hosted checkout `client_secret`.
    pub client_secret_hash: Option<Redacted<Vec<u8>>>,
    /// Non-sensitive tokenized card metadata, if attached.
    pub card: Option<CardSummary>,
    /// Optional customer email.
    pub customer_email: Option<String>,
    /// Optional payment description.
    pub description: Option<String>,
    /// Arbitrary merchant metadata JSON.
    pub metadata: serde_json::Value,
    /// Next customer action payload (e.g. 3DS2 challenge URL), if any.
    pub next_action: Option<serde_json::Value>,
    /// Canonical decline code if failed.
    pub failure_code: Option<CanonicalDeclineCode>,
    /// Human-readable failure reason if failed.
    pub failure_message: Option<String>,
    /// Optimistic concurrency version (`>= 1`).
    pub version: u64,
    /// Expiration timestamp.
    pub expires_at: OffsetDateTime,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

impl PaymentIntentRow {
    /// Converts this database row into a domain [`PaymentIntentSnapshot`].
    pub fn to_snapshot(&self) -> Result<PaymentIntentSnapshot, StorageError> {
        let amount = PositiveMinorUnits::new(self.amount_minor)?;
        let captured_amount = NonNegativeMinorUnits::new(self.captured_minor)?;
        let refunded_amount = NonNegativeMinorUnits::new(self.refunded_minor)?;

        Ok(PaymentIntentSnapshot {
            id: self.id,
            merchant_id: self.merchant_id,
            amount,
            captured_amount,
            refunded_amount,
            currency: self.currency,
            capture_method: self.capture_method,
            card: self.card.clone(),
            customer_email: self.customer_email.clone(),
            description: self.description.clone(),
            metadata: self.metadata.clone(),
            version: self.version,
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
            last_decline_code: self.failure_code,
            failure_reason: self.failure_message.clone(),
        })
    }

    /// Reconstructs and validates a compile-time typestate [`HydratedIntent`].
    pub fn to_hydrated(&self) -> Result<HydratedIntent, StorageError> {
        let snapshot = self.to_snapshot()?;
        Ok(HydratedIntent::from_snapshot(self.status, snapshot)?)
    }
}

impl TryFrom<RawPaymentIntentRow> for PaymentIntentRow {
    type Error = StorageError;

    fn try_from(raw: RawPaymentIntentRow) -> Result<Self, Self::Error> {
        let currency = Currency::from_str(raw.currency.trim())?;
        let capture_method = CaptureMethod::from_str(&raw.capture_method)?;
        let status = PaymentIntentStatus::from_str(&raw.status)?;
        let version = u64::try_from(raw.version).map_err(|_| {
            StorageError::InvalidData(format!("invalid negative version: {}", raw.version))
        })?;

        let card = match raw.vault_token_id {
            Some(token_raw) => {
                let token_id = VaultTokenId::parse(token_raw)?;
                let bin = raw.card_bin.ok_or_else(|| {
                    StorageError::InvalidData("missing card_bin for tokenized intent".to_owned())
                })?;
                let last4 = raw.card_last4.map(|v| v.trim().to_owned()).ok_or_else(|| {
                    StorageError::InvalidData("missing card_last4 for tokenized intent".to_owned())
                })?;
                let brand_str = raw.card_brand.ok_or_else(|| {
                    StorageError::InvalidData("missing card_brand for tokenized intent".to_owned())
                })?;
                let brand = CardBrand::from_str(&brand_str)?;
                let exp_month_i16 = raw.card_exp_month.ok_or_else(|| {
                    StorageError::InvalidData(
                        "missing card_exp_month for tokenized intent".to_owned(),
                    )
                })?;
                let exp_year_i16 = raw.card_exp_year.ok_or_else(|| {
                    StorageError::InvalidData(
                        "missing card_exp_year for tokenized intent".to_owned(),
                    )
                })?;
                let exp_month = u8::try_from(exp_month_i16).map_err(|_| {
                    StorageError::InvalidData("invalid card_exp_month in storage".to_owned())
                })?;
                let exp_year = u16::try_from(exp_year_i16).map_err(|_| {
                    StorageError::InvalidData("invalid card_exp_year in storage".to_owned())
                })?;

                Some(CardSummary::new(
                    token_id, bin, last4, brand, exp_month, exp_year,
                )?)
            }
            None => None,
        };

        let failure_code = raw
            .failure_code
            .as_deref()
            .map(CanonicalDeclineCode::from_str)
            .transpose()?;

        Ok(Self {
            id: PaymentIntentId::from_uuid(raw.id),
            merchant_id: MerchantId::from_uuid(raw.merchant_id),
            amount_minor: raw.amount_minor,
            authorized_minor: raw.authorized_minor,
            captured_minor: raw.captured_minor,
            refunded_minor: raw.refunded_minor,
            currency,
            capture_method,
            status,
            client_secret_hash: raw.client_secret_hash.map(Redacted::new),
            card,
            customer_email: raw.customer_email,
            description: raw.description,
            metadata: raw.metadata,
            next_action: raw.next_action,
            failure_code,
            failure_message: raw.failure_message,
            version,
            expires_at: raw.expires_at,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
        })
    }
}

/// Filter parameters for paginated payment intent listings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentIntentFilter {
    /// Optional merchant scope (`Some` for merchant API/portal, `None` for back-office admin).
    pub merchant_id: Option<MerchantId>,
    /// Optional status filter.
    pub status: Option<PaymentIntentStatus>,
    /// Optional currency filter.
    pub currency: Option<Currency>,
    /// Optional PoP provider ID filter (matches any attempt on the intent).
    pub provider_id: Option<String>,
    /// Optional search query matching intent ID, card last4, or customer email.
    pub search: Option<String>,
    /// Maximum number of rows (`1..=200`).
    pub limit: i64,
    /// Pagination offset (`>= 0`).
    pub offset: i64,
}

impl Default for PaymentIntentFilter {
    fn default() -> Self {
        Self {
            merchant_id: None,
            status: None,
            currency: None,
            provider_id: None,
            search: None,
            limit: 50,
            offset: 0,
        }
    }
}

/// Persisted row from `payment_attempts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentAttemptRow {
    /// Attempt ID.
    pub id: PaymentAttemptId,
    /// Parent payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// 1-based attempt sequence number per intent.
    pub attempt_number: i32,
    /// Upstream PoP provider ID.
    pub provider_id: String,
    /// Attempt outcome status.
    pub status: PaymentAttemptStatus,
    /// Upstream processor reference, if returned.
    pub pop_reference: Option<String>,
    /// Issuer authorization code, if returned.
    pub auth_code: Option<String>,
    /// Canonical decline code, if declined.
    pub canonical_decline_code: Option<CanonicalDeclineCode>,
    /// Raw upstream decline/error code, if returned.
    pub raw_provider_code: Option<String>,
    /// Observed upstream round-trip latency in milliseconds.
    pub latency_ms: Option<i32>,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Parameters for creating a new `PENDING` payment attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPaymentAttempt {
    /// Optional explicit attempt ID (generates UUIDv7 if `None`).
    pub id: Option<PaymentAttemptId>,
    /// Parent payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// 1-based attempt sequence number (`> 0`).
    pub attempt_number: i32,
    /// Selected PoP provider identifier.
    pub provider_id: String,
}

/// Parameters for finalizing a payment attempt after receiving the PoP response/timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePaymentAttempt {
    /// Target attempt ID.
    pub id: PaymentAttemptId,
    /// Final attempt status.
    pub status: PaymentAttemptStatus,
    /// Upstream processor reference, if returned.
    pub pop_reference: Option<String>,
    /// Issuer authorization code, if returned.
    pub auth_code: Option<String>,
    /// Canonical decline code, if declined.
    pub canonical_decline_code: Option<CanonicalDeclineCode>,
    /// Raw upstream code, if returned.
    pub raw_provider_code: Option<String>,
    /// Observed latency in milliseconds.
    pub latency_ms: Option<i32>,
}

/// Persisted row from `refunds`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefundRow {
    /// Refund ID.
    pub id: RefundId,
    /// Parent payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Refund amount in minor units (`> 0`).
    pub amount_minor: i64,
    /// ISO 4217 currency.
    pub currency: Currency,
    /// Refund status.
    pub status: RefundStatus,
    /// Optional merchant-provided refund reason.
    pub reason: Option<String>,
    /// Upstream PoP refund reference, if returned.
    pub pop_reference: Option<String>,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Parameters for inserting a new refund record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRefund {
    /// Optional explicit refund ID (generates UUIDv7 if `None`).
    pub id: Option<RefundId>,
    /// Parent payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Strictly positive refund amount in minor units.
    pub amount: PositiveMinorUnits,
    /// ISO 4217 currency.
    pub currency: Currency,
    /// Initial refund status.
    pub status: RefundStatus,
    /// Optional reason.
    pub reason: Option<String>,
    /// Optional upstream PoP reference.
    pub pop_reference: Option<String>,
}

/// Inserts a newly created [`PaymentIntent<Created>`] at `version = 1` with its hashed `client_secret`.
pub async fn insert_intent(
    tx: &mut Transaction<'_, Postgres>,
    intent: &PaymentIntent<Created>,
    client_secret_hash: &[u8],
) -> Result<(), StorageError> {
    let version = i64::try_from(intent.version())
        .map_err(|_| StorageError::InvalidData("version overflow".to_owned()))?;

    sqlx::query!(
        r#"
        INSERT INTO payment_intents (
            id,
            merchant_id,
            amount_minor,
            authorized_minor,
            captured_minor,
            refunded_minor,
            currency,
            capture_method,
            status,
            client_secret_hash,
            customer_email,
            description,
            metadata,
            version,
            expires_at,
            created_at,
            updated_at
        )
        VALUES (
            $1, $2, $3, 0, 0, 0, $4,
            $5::text::capture_method,
            $6::text::payment_intent_status,
            $7, $8, $9, $10, $11, $12, $13, $14
        )
        "#,
        intent.id().into_uuid(),
        intent.merchant_id().into_uuid(),
        intent.amount().get(),
        intent.currency().as_str(),
        intent.capture_method().as_str(),
        intent.status().as_str(),
        client_secret_hash,
        intent.customer_email(),
        intent.description(),
        intent.metadata(),
        version,
        intent.expires_at(),
        intent.created_at(),
        intent.updated_at()
    )
    .execute(&mut **tx)
    .await?;

    Ok(())
}

/// Loads a payment intent strictly scoped to `(id, merchant_id)` to prevent cross-tenant IDOR.
pub async fn load_intent_for_merchant<'e>(
    executor: impl PgExecutor<'e>,
    id: PaymentIntentId,
    merchant_id: MerchantId,
) -> Result<Option<PaymentIntentRow>, StorageError> {
    let raw = sqlx::query_as!(
        RawPaymentIntentRow,
        r#"
        SELECT
            id,
            merchant_id,
            amount_minor,
            authorized_minor,
            captured_minor,
            refunded_minor,
            currency::text AS "currency!",
            capture_method::text AS "capture_method!",
            status::text AS "status!",
            client_secret_hash,
            vault_token_id,
            card_bin,
            card_last4::text AS card_last4,
            card_brand,
            card_exp_month,
            card_exp_year,
            customer_email,
            description,
            metadata,
            next_action,
            failure_code,
            failure_message,
            version,
            expires_at,
            created_at,
            updated_at
        FROM payment_intents
        WHERE id = $1
          AND merchant_id = $2
        "#,
        id.into_uuid(),
        merchant_id.into_uuid()
    )
    .fetch_optional(executor)
    .await?;

    raw.map(PaymentIntentRow::try_from).transpose()
}

/// Loads a payment intent by ID without merchant scoping (for hosted checkout `client_secret`
/// verification, background reconcilers, and back-office admin).
pub async fn load_intent_by_id<'e>(
    executor: impl PgExecutor<'e>,
    id: PaymentIntentId,
) -> Result<Option<PaymentIntentRow>, StorageError> {
    let raw = sqlx::query_as!(
        RawPaymentIntentRow,
        r#"
        SELECT
            id,
            merchant_id,
            amount_minor,
            authorized_minor,
            captured_minor,
            refunded_minor,
            currency::text AS "currency!",
            capture_method::text AS "capture_method!",
            status::text AS "status!",
            client_secret_hash,
            vault_token_id,
            card_bin,
            card_last4::text AS card_last4,
            card_brand,
            card_exp_month,
            card_exp_year,
            customer_email,
            description,
            metadata,
            next_action,
            failure_code,
            failure_message,
            version,
            expires_at,
            created_at,
            updated_at
        FROM payment_intents
        WHERE id = $1
        "#,
        id.into_uuid()
    )
    .fetch_optional(executor)
    .await?;

    raw.map(PaymentIntentRow::try_from).transpose()
}

/// Persists a transitioned [`PaymentIntentSnapshot`] using optimistic concurrency locking.
///
/// Domain transitions in `crates/domain` increment `snapshot.version` by `1`, so this checks
/// `WHERE id = $1 AND version = (snapshot.version - 1)` and atomically increments `version = version + 1`.
/// Returns [`StorageError::ConcurrencyConflict`] when `rows_affected() == 0`.
pub async fn update_intent_optimistic(
    tx: &mut Transaction<'_, Postgres>,
    snapshot: &PaymentIntentSnapshot,
    new_status: PaymentIntentStatus,
    next_action: Option<&serde_json::Value>,
) -> Result<(), StorageError> {
    let expected_u64 = snapshot.version.checked_sub(1).ok_or_else(|| {
        StorageError::InvalidData("snapshot version must be >= 2 for optimistic update".to_owned())
    })?;
    if expected_u64 == 0 {
        return Err(StorageError::InvalidData(
            "snapshot version must be >= 2 after domain transition".to_owned(),
        ));
    }
    let expected_version = i64::try_from(expected_u64)
        .map_err(|_| StorageError::InvalidData("version overflow".to_owned()))?;

    let authorized_minor = if matches!(
        new_status,
        PaymentIntentStatus::Authorized
            | PaymentIntentStatus::Captured
            | PaymentIntentStatus::PartiallyCaptured
            | PaymentIntentStatus::PartiallyRefunded
            | PaymentIntentStatus::Refunded
    ) {
        snapshot.amount.get()
    } else {
        0
    };

    let vault_token_id = snapshot.card.as_ref().map(|c| c.token_id.as_str());
    let card_bin = snapshot.card.as_ref().map(|c| c.bin.as_str());
    let card_last4 = snapshot.card.as_ref().map(|c| c.last4.as_str());
    let card_brand = snapshot.card.as_ref().map(|c| c.brand.as_str());
    let card_exp_month = snapshot.card.as_ref().map(|c| i16::from(c.exp_month));
    let card_exp_year = snapshot
        .card
        .as_ref()
        .map(|c| i16::try_from(c.exp_year))
        .transpose()
        .map_err(|_| StorageError::InvalidData("card_exp_year overflow".to_owned()))?;

    let failure_code = snapshot.last_decline_code.map(|c| c.as_str());
    let failure_message = snapshot.failure_reason.as_deref();

    let result = sqlx::query!(
        r#"
        UPDATE payment_intents
        SET status = $3::text::payment_intent_status,
            authorized_minor = $4,
            captured_minor = $5,
            refunded_minor = $6,
            vault_token_id = $7,
            card_bin = $8,
            card_last4 = $9,
            card_brand = $10,
            card_exp_month = $11,
            card_exp_year = $12,
            next_action = $13,
            failure_code = $14,
            failure_message = $15,
            version = version + 1,
            updated_at = $16
        WHERE id = $1
          AND version = $2
        "#,
        snapshot.id.into_uuid(),
        expected_version,
        new_status.as_str(),
        authorized_minor,
        snapshot.captured_amount.get(),
        snapshot.refunded_amount.get(),
        vault_token_id,
        card_bin,
        card_last4,
        card_brand,
        card_exp_month,
        card_exp_year,
        next_action,
        failure_code,
        failure_message,
        snapshot.updated_at
    )
    .execute(&mut **tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::ConcurrencyConflict);
    }
    Ok(())
}

/// Inserts a new `PENDING` payment attempt row.
pub async fn insert_attempt<'e>(
    executor: impl PgExecutor<'e>,
    attempt: &NewPaymentAttempt,
) -> Result<PaymentAttemptRow, StorageError> {
    let id = attempt.id.unwrap_or_default();
    let row = sqlx::query!(
        r#"
        INSERT INTO payment_attempts (
            id,
            payment_intent_id,
            attempt_number,
            provider_id,
            status
        )
        VALUES ($1, $2, $3, $4, 'PENDING'::payment_attempt_status)
        RETURNING
            id,
            payment_intent_id,
            attempt_number,
            provider_id,
            status::text AS "status!",
            pop_reference,
            auth_code,
            canonical_decline_code,
            raw_provider_code,
            latency_ms,
            created_at,
            updated_at
        "#,
        id.into_uuid(),
        attempt.payment_intent_id.into_uuid(),
        attempt.attempt_number,
        &attempt.provider_id
    )
    .fetch_one(executor)
    .await?;

    Ok(PaymentAttemptRow {
        id: PaymentAttemptId::from_uuid(row.id),
        payment_intent_id: PaymentIntentId::from_uuid(row.payment_intent_id),
        attempt_number: row.attempt_number,
        provider_id: row.provider_id,
        status: PaymentAttemptStatus::from_str(&row.status)?,
        pop_reference: row.pop_reference,
        auth_code: row.auth_code,
        canonical_decline_code: row
            .canonical_decline_code
            .as_deref()
            .map(CanonicalDeclineCode::from_str)
            .transpose()?,
        raw_provider_code: row.raw_provider_code,
        latency_ms: row.latency_ms,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Updates an existing payment attempt with its upstream outcome and latency.
pub async fn update_attempt<'e>(
    executor: impl PgExecutor<'e>,
    update: &UpdatePaymentAttempt,
) -> Result<(), StorageError> {
    let decline_code = update.canonical_decline_code.map(|c| c.as_str());
    let result = sqlx::query!(
        r#"
        UPDATE payment_attempts
        SET status = $2::text::payment_attempt_status,
            pop_reference = COALESCE($3, pop_reference),
            auth_code = COALESCE($4, auth_code),
            canonical_decline_code = $5,
            raw_provider_code = $6,
            latency_ms = COALESCE($7, latency_ms),
            updated_at = now()
        WHERE id = $1
        "#,
        update.id.into_uuid(),
        update.status.as_str(),
        update.pop_reference.as_deref(),
        update.auth_code.as_deref(),
        decline_code,
        update.raw_provider_code.as_deref(),
        update.latency_ms
    )
    .execute(executor)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Lists all attempts for a payment intent ordered by ascending `attempt_number`.
pub async fn list_attempts_for_intent<'e>(
    executor: impl PgExecutor<'e>,
    payment_intent_id: PaymentIntentId,
) -> Result<Vec<PaymentAttemptRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            payment_intent_id,
            attempt_number,
            provider_id,
            status::text AS "status!",
            pop_reference,
            auth_code,
            canonical_decline_code,
            raw_provider_code,
            latency_ms,
            created_at,
            updated_at
        FROM payment_attempts
        WHERE payment_intent_id = $1
        ORDER BY attempt_number ASC
        "#,
        payment_intent_id.into_uuid()
    )
    .fetch_all(executor)
    .await?;

    let mut attempts = Vec::with_capacity(rows.len());
    for row in rows {
        attempts.push(PaymentAttemptRow {
            id: PaymentAttemptId::from_uuid(row.id),
            payment_intent_id: PaymentIntentId::from_uuid(row.payment_intent_id),
            attempt_number: row.attempt_number,
            provider_id: row.provider_id,
            status: PaymentAttemptStatus::from_str(&row.status)?,
            pop_reference: row.pop_reference,
            auth_code: row.auth_code,
            canonical_decline_code: row
                .canonical_decline_code
                .as_deref()
                .map(CanonicalDeclineCode::from_str)
                .transpose()?,
            raw_provider_code: row.raw_provider_code,
            latency_ms: row.latency_ms,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    Ok(attempts)
}

/// Loads a single payment attempt by its ID.
pub async fn load_attempt_by_id<'e>(
    executor: impl PgExecutor<'e>,
    id: PaymentAttemptId,
) -> Result<Option<PaymentAttemptRow>, StorageError> {
    let row = sqlx::query!(
        r#"
        SELECT
            id,
            payment_intent_id,
            attempt_number,
            provider_id,
            status::text AS "status!",
            pop_reference,
            auth_code,
            canonical_decline_code,
            raw_provider_code,
            latency_ms,
            created_at,
            updated_at
        FROM payment_attempts
        WHERE id = $1
        "#,
        id.into_uuid()
    )
    .fetch_optional(executor)
    .await?;

    row.map(|r| {
        Ok(PaymentAttemptRow {
            id: PaymentAttemptId::from_uuid(r.id),
            payment_intent_id: PaymentIntentId::from_uuid(r.payment_intent_id),
            attempt_number: r.attempt_number,
            provider_id: r.provider_id,
            status: PaymentAttemptStatus::from_str(&r.status)?,
            pop_reference: r.pop_reference,
            auth_code: r.auth_code,
            canonical_decline_code: r
                .canonical_decline_code
                .as_deref()
                .map(CanonicalDeclineCode::from_str)
                .transpose()?,
            raw_provider_code: r.raw_provider_code,
            latency_ms: r.latency_ms,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    })
    .transpose()
}

/// Inserts a refund record for a payment intent.
pub async fn insert_refund<'e>(
    executor: impl PgExecutor<'e>,
    refund: &NewRefund,
) -> Result<RefundRow, StorageError> {
    let id = refund.id.unwrap_or_default();
    let row = sqlx::query!(
        r#"
        INSERT INTO refunds (
            id,
            payment_intent_id,
            merchant_id,
            amount_minor,
            currency,
            status,
            reason,
            pop_reference
        )
        VALUES ($1, $2, $3, $4, $5, $6::text::refund_status, $7, $8)
        RETURNING
            id,
            payment_intent_id,
            merchant_id,
            amount_minor,
            currency::text AS "currency!",
            status::text AS "status!",
            reason,
            pop_reference,
            created_at,
            updated_at
        "#,
        id.into_uuid(),
        refund.payment_intent_id.into_uuid(),
        refund.merchant_id.into_uuid(),
        refund.amount.get(),
        refund.currency.as_str(),
        refund.status.as_str(),
        refund.reason.as_deref(),
        refund.pop_reference.as_deref()
    )
    .fetch_one(executor)
    .await?;

    Ok(RefundRow {
        id: RefundId::from_uuid(row.id),
        payment_intent_id: PaymentIntentId::from_uuid(row.payment_intent_id),
        merchant_id: MerchantId::from_uuid(row.merchant_id),
        amount_minor: row.amount_minor,
        currency: Currency::from_str(row.currency.trim())?,
        status: RefundStatus::from_str(&row.status)?,
        reason: row.reason,
        pop_reference: row.pop_reference,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Updates the status and optional upstream reference of a refund record.
pub async fn update_refund_status<'e>(
    executor: impl PgExecutor<'e>,
    id: RefundId,
    status: RefundStatus,
    pop_reference: Option<&str>,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE refunds
        SET status = $2::text::refund_status,
            pop_reference = COALESCE($3, pop_reference),
            updated_at = now()
        WHERE id = $1
        "#,
        id.into_uuid(),
        status.as_str(),
        pop_reference
    )
    .execute(executor)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Lists all refunds associated with a payment intent, ordered newest-first.
pub async fn list_refunds_for_intent<'e>(
    executor: impl PgExecutor<'e>,
    payment_intent_id: PaymentIntentId,
) -> Result<Vec<RefundRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            payment_intent_id,
            merchant_id,
            amount_minor,
            currency::text AS "currency!",
            status::text AS "status!",
            reason,
            pop_reference,
            created_at,
            updated_at
        FROM refunds
        WHERE payment_intent_id = $1
        ORDER BY created_at DESC
        "#,
        payment_intent_id.into_uuid()
    )
    .fetch_all(executor)
    .await?;

    let mut refunds = Vec::with_capacity(rows.len());
    for row in rows {
        refunds.push(RefundRow {
            id: RefundId::from_uuid(row.id),
            payment_intent_id: PaymentIntentId::from_uuid(row.payment_intent_id),
            merchant_id: MerchantId::from_uuid(row.merchant_id),
            amount_minor: row.amount_minor,
            currency: Currency::from_str(row.currency.trim())?,
            status: RefundStatus::from_str(&row.status)?,
            reason: row.reason,
            pop_reference: row.pop_reference,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    Ok(refunds)
}

/// Computes the cumulative `SUCCEEDED` refund amount for `payment_intent_id`.
pub async fn sum_succeeded_refunds<'e>(
    executor: impl PgExecutor<'e>,
    payment_intent_id: PaymentIntentId,
) -> Result<NonNegativeMinorUnits, StorageError> {
    let total = sqlx::query_scalar!(
        r#"
        SELECT COALESCE(SUM(amount_minor), 0)::bigint AS "total!"
        FROM refunds
        WHERE payment_intent_id = $1
          AND status = 'SUCCEEDED'::refund_status
        "#,
        payment_intent_id.into_uuid()
    )
    .fetch_one(executor)
    .await?;

    Ok(NonNegativeMinorUnits::new(total)?)
}

/// Lists payment intents matching rich filter criteria, ordered newest-first.
pub async fn list_intents_filtered(
    pool: &PgPool,
    filter: &PaymentIntentFilter,
) -> Result<Vec<PaymentIntentRow>, StorageError> {
    let bounded_limit = filter.limit.clamp(1, 200);
    let bounded_offset = filter.offset.max(0);

    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT \
            pi.id, \
            pi.merchant_id, \
            pi.amount_minor, \
            pi.authorized_minor, \
            pi.captured_minor, \
            pi.refunded_minor, \
            pi.currency::text AS currency, \
            pi.capture_method::text AS capture_method, \
            pi.status::text AS status, \
            pi.client_secret_hash, \
            pi.vault_token_id, \
            pi.card_bin, \
            pi.card_last4::text AS card_last4, \
            pi.card_brand, \
            pi.card_exp_month, \
            pi.card_exp_year, \
            pi.customer_email, \
            pi.description, \
            pi.metadata, \
            pi.next_action, \
            pi.failure_code, \
            pi.failure_message, \
            pi.version, \
            pi.expires_at, \
            pi.created_at, \
            pi.updated_at \
         FROM payment_intents pi \
         WHERE 1=1",
    );

    if let Some(merchant_id) = filter.merchant_id {
        qb.push(" AND pi.merchant_id = ")
            .push_bind(merchant_id.into_uuid());
    }
    if let Some(status) = filter.status {
        qb.push(" AND pi.status = ")
            .push_bind(status.as_str())
            .push("::text::payment_intent_status");
    }
    if let Some(currency) = filter.currency {
        qb.push(" AND pi.currency = ").push_bind(currency.as_str());
    }
    if let Some(provider_id) = filter.provider_id.as_deref().filter(|s| !s.is_empty()) {
        qb.push(
            " AND EXISTS (SELECT 1 FROM payment_attempts pa WHERE pa.payment_intent_id = pi.id AND pa.provider_id = ",
        )
        .push_bind(provider_id)
        .push(")");
    }
    if let Some(search) = filter
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let escaped = search
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        qb.push(" AND (pi.id::text ILIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR pi.card_last4::text ILIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR pi.customer_email ILIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }

    qb.push(" ORDER BY pi.created_at DESC LIMIT ")
        .push_bind(bounded_limit)
        .push(" OFFSET ")
        .push_bind(bounded_offset);

    let raws = qb
        .build_query_as::<RawPaymentIntentRow>()
        .fetch_all(pool)
        .await?;

    let mut intents = Vec::with_capacity(raws.len());
    for raw in raws {
        intents.push(PaymentIntentRow::try_from(raw)?);
    }
    Ok(intents)
}

/// Lists payment intents stuck in `UNKNOWN_PENDING_RECON` older than `min_age_seconds`, oldest-first.
pub async fn list_unknown_pending_recon(
    pool: &PgPool,
    min_age_seconds: i64,
    limit: i64,
) -> Result<Vec<PaymentIntentRow>, StorageError> {
    let bounded_limit = limit.clamp(1, 200);
    let cutoff = OffsetDateTime::now_utc() - Duration::seconds(min_age_seconds.max(0));

    let raws = sqlx::query_as!(
        RawPaymentIntentRow,
        r#"
        SELECT
            id,
            merchant_id,
            amount_minor,
            authorized_minor,
            captured_minor,
            refunded_minor,
            currency::text AS "currency!",
            capture_method::text AS "capture_method!",
            status::text AS "status!",
            client_secret_hash,
            vault_token_id,
            card_bin,
            card_last4::text AS card_last4,
            card_brand,
            card_exp_month,
            card_exp_year,
            customer_email,
            description,
            metadata,
            next_action,
            failure_code,
            failure_message,
            version,
            expires_at,
            created_at,
            updated_at
        FROM payment_intents
        WHERE status = 'UNKNOWN_PENDING_RECON'::payment_intent_status
          AND updated_at <= $1
        ORDER BY updated_at ASC
        LIMIT $2
        "#,
        cutoff,
        bounded_limit
    )
    .fetch_all(pool)
    .await?;

    let mut intents = Vec::with_capacity(raws.len());
    for raw in raws {
        intents.push(PaymentIntentRow::try_from(raw)?);
    }
    Ok(intents)
}
