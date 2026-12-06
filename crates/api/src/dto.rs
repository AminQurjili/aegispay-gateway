//! OpenAPI 3.1 Data Transfer Objects (DTOs) for all AegisPay REST endpoints.

use ledger::{
    AccountGroupBalance, CurrencyTrialBalance, LedgerEntryDetail, LedgerJournalSummary,
    LedgerJournalWithEntries, MerchantCurrencyBalance, MerchantLedgerEntryRow,
};
use routing::CircuitBreakerStatus;
use serde::{Deserialize, Serialize};
use storage::audit::AuditLogRow;
use storage::auth::{ApiKeyRow, UserRole};
use storage::merchants::MerchantRow;
use storage::payments::{PaymentAttemptRow, PaymentIntentRow, RefundRow};
use storage::pops::PopConfigRow;
use storage::webhooks::{WebhookDeliveryRow, WebhookEndpointRow};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Computes `numerator / denominator` as a percentage with 1 decimal place using integer math only.
#[must_use]
pub fn compute_rate_pct(numerator: u64, denominator: u64) -> f64 {
    if denominator == 0 {
        return 0.0;
    }
    let num = u128::from(numerator);
    let den = u128::from(denominator);
    let tenths = (num * 1_000 + (den / 2)) / den;
    let clamped = tenths.min(1_000);
    let whole = clamped / 10;
    let frac = clamped % 10;
    format!("{whole}.{frac}").parse::<f64>().unwrap_or(0.0)
}

/// Basic liveness check response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HealthResponse {
    /// Service status string (`"ok"`).
    pub status: String,
    /// Service identifier (`"api"`).
    pub service: String,
}

/// Health status of an individual infrastructure or PoP dependency.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServiceHealthItem {
    /// Component name (`"api"`, `"postgres"`, `"valkey"`, `"vault_proxy"`, `"pop_sim_primary"`, `"pop_sim_backup"`).
    pub name: String,
    /// Health classification (`"healthy"`, `"degraded"`, or `"down"`).
    pub status: String,
    /// Measured check latency in milliseconds, if applicable.
    pub latency_ms: Option<u64>,
    /// Optional non-sensitive status detail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Readiness probe response (`GET /readyz`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReadyResponse {
    /// Overall readiness (`"ready"` or `"not_ready"`).
    pub status: String,
    /// Per-dependency check outcomes.
    pub checks: Vec<ServiceHealthItem>,
}

/// Public system status response (`GET /v1/public/status`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SystemStatusResponse {
    /// Overall status (`"healthy"`, `"degraded"`, or `"down"`).
    pub overall_status: String,
    /// UTC timestamp when checks completed.
    #[serde(with = "time::serde::rfc3339")]
    pub checked_at: OffsetDateTime,
    /// Individual service status items.
    pub services: Vec<ServiceHealthItem>,
}

/// Login request payload (`POST /v1/auth/login`).
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct LoginRequest {
    /// Account email address.
    pub email: String,
    /// Account plaintext password (verified with Argon2id, never logged).
    pub password: String,
}

/// Authenticated user summary returned by `/v1/auth/me` and `/v1/auth/login`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthUserDto {
    /// Canonical user UUID.
    pub user_id: Uuid,
    /// Alias user UUID for frontend compatibility.
    pub id: Uuid,
    /// User email address.
    pub email: String,
    /// Assigned RBAC role (`MERCHANT_OWNER`, `SUPER_ADMIN`, etc.).
    pub role: String,
    /// Owning merchant tenant ID (`null` for back-office admins).
    pub merchant_id: Option<Uuid>,
    /// Owning merchant display name, if applicable.
    pub merchant_name: Option<String>,
}

/// Login response envelope (`POST /v1/auth/login`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginResponse {
    /// Authenticated user ID.
    pub user_id: Uuid,
    /// Authenticated email.
    pub email: String,
    /// Assigned RBAC role.
    pub role: String,
    /// Owning merchant ID, if any.
    pub merchant_id: Option<Uuid>,
    /// Nested user object for portal session hydration.
    pub user: AuthUserDto,
}

/// Logout confirmation response (`POST /v1/auth/logout`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LogoutResponse {
    /// Always `true`.
    pub ok: bool,
}

/// Non-sensitive tokenized card metadata attached to a [`PaymentIntentDto`].
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CardSummaryDto {
    /// Opaque vault token identifier (`tok_...`).
    pub token_id: String,
    /// Bank Identification Number (6-8 digits).
    pub bin: String,
    /// Last 4 digits.
    pub last4: String,
    /// Card network brand (`VISA`, `MASTERCARD`, etc.).
    pub brand: String,
    /// Expiration month (`1..=12`).
    pub exp_month: u8,
    /// Expiration 4-digit year.
    pub exp_year: u16,
}

/// Upstream processor attempt details.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaymentAttemptDto {
    /// Attempt ID.
    pub id: Uuid,
    /// Parent payment intent ID.
    pub payment_intent_id: Uuid,
    /// 1-based attempt sequence number.
    pub attempt_number: i32,
    /// Upstream PoP provider ID (`pop_sim_primary`, etc.).
    pub provider_id: String,
    /// Alias of `provider_id` for UI display.
    pub pop_name: String,
    /// Attempt outcome status.
    pub status: String,
    /// Upstream processor reference, if returned.
    pub pop_reference: Option<String>,
    /// Issuer authorization code, if returned.
    pub auth_code: Option<String>,
    /// Canonical decline code, if declined.
    pub canonical_decline_code: Option<String>,
    /// Raw upstream decline code, if returned.
    pub raw_provider_code: Option<String>,
    /// Observed upstream latency in milliseconds.
    pub latency_ms: Option<i32>,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl From<PaymentAttemptRow> for PaymentAttemptDto {
    fn from(row: PaymentAttemptRow) -> Self {
        let provider = row.provider_id.clone();
        Self {
            id: row.id.into_uuid(),
            payment_intent_id: row.payment_intent_id.into_uuid(),
            attempt_number: row.attempt_number,
            provider_id: row.provider_id,
            pop_name: provider,
            status: row.status.as_str().to_owned(),
            pop_reference: row.pop_reference,
            auth_code: row.auth_code,
            canonical_decline_code: row.canonical_decline_code.map(|c| c.as_str().to_owned()),
            raw_provider_code: row.raw_provider_code,
            latency_ms: row.latency_ms,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Refund record details.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RefundDto {
    /// Refund ID.
    pub id: Uuid,
    /// Parent payment intent ID.
    pub payment_intent_id: Uuid,
    /// Owning merchant tenant ID.
    pub merchant_id: Uuid,
    /// Refund amount in minor units.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Refund status (`PENDING`, `SUCCEEDED`, `FAILED`).
    pub status: String,
    /// Optional refund reason.
    pub reason: Option<String>,
    /// Upstream PoP refund reference, if any.
    pub pop_reference: Option<String>,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl From<RefundRow> for RefundDto {
    fn from(row: RefundRow) -> Self {
        Self {
            id: row.id.into_uuid(),
            payment_intent_id: row.payment_intent_id.into_uuid(),
            merchant_id: row.merchant_id.into_uuid(),
            amount_minor: row.amount_minor,
            currency: row.currency.as_str().to_owned(),
            status: row.status.as_str().to_owned(),
            reason: row.reason,
            pop_reference: row.pop_reference,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Canonical PaymentIntent resource representation (contains zero raw PAN/CVV or `client_secret_hash`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaymentIntentDto {
    /// Payment intent ID.
    pub id: Uuid,
    /// Owning merchant tenant ID.
    pub merchant_id: Uuid,
    /// Requested minor units (`> 0`).
    pub amount_minor: i64,
    /// Authorized minor units (`>= 0`).
    pub authorized_minor: i64,
    /// Cumulative captured minor units (`>= 0`).
    pub captured_minor: i64,
    /// Cumulative refunded minor units (`>= 0`).
    pub refunded_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Capture behavior (`AUTOMATIC` or `MANUAL`).
    pub capture_method: String,
    /// Current lifecycle status.
    pub status: String,
    /// Non-sensitive tokenized card metadata, if attached.
    pub card: Option<CardSummaryDto>,
    /// Optional customer email.
    pub customer_email: Option<String>,
    /// Optional payment description.
    pub description: Option<String>,
    /// Arbitrary merchant metadata JSON.
    pub metadata: serde_json::Value,
    /// Next customer action payload (e.g. 3DS2 challenge URL), if any.
    pub next_action: Option<serde_json::Value>,
    /// Canonical decline code if failed.
    pub failure_code: Option<String>,
    /// Human-readable failure reason if failed.
    pub failure_message: Option<String>,
    /// Optimistic concurrency version.
    pub version: u64,
    /// Expiration timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Attached upstream attempts (populated on detail endpoints).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Vec<PaymentAttemptDto>>,
    /// Attached refunds (populated on detail endpoints).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refunds: Option<Vec<RefundDto>>,
    /// Attached merchant ledger entries (populated on portal detail endpoint).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ledger_entries: Option<Vec<MerchantLedgerEntryDto>>,
}

impl From<PaymentIntentRow> for PaymentIntentDto {
    fn from(row: PaymentIntentRow) -> Self {
        Self {
            id: row.id.into_uuid(),
            merchant_id: row.merchant_id.into_uuid(),
            amount_minor: row.amount_minor,
            authorized_minor: row.authorized_minor,
            captured_minor: row.captured_minor,
            refunded_minor: row.refunded_minor,
            currency: row.currency.as_str().to_owned(),
            capture_method: row.capture_method.as_str().to_owned(),
            status: row.status.as_str().to_owned(),
            card: row.card.map(|c| CardSummaryDto {
                token_id: c.token_id.into_string(),
                bin: c.bin,
                last4: c.last4,
                brand: c.brand.as_str().to_owned(),
                exp_month: c.exp_month,
                exp_year: c.exp_year,
            }),
            customer_email: row.customer_email,
            description: row.description,
            metadata: row.metadata,
            next_action: row.next_action,
            failure_code: row.failure_code.map(|c| c.as_str().to_owned()),
            failure_message: row.failure_message,
            version: row.version,
            expires_at: row.expires_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
            attempts: None,
            refunds: None,
            ledger_entries: None,
        }
    }
}

/// Request payload for `POST /v1/payment_intents`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreatePaymentIntentRequest {
    /// Strictly positive integer minor-unit amount (`> 0`).
    pub amount_minor: i64,
    /// ISO 4217 3-letter currency code (`USD`, `EUR`, `GBP`, `AED`, `KWD`, `JPY`).
    pub currency: String,
    /// Capture method (`AUTOMATIC` or `MANUAL`, defaults to `AUTOMATIC`).
    #[serde(default)]
    pub capture_method: Option<String>,
    /// Alias for `capture_method`.
    #[serde(default)]
    pub capture_mode: Option<String>,
    /// Optional customer email address.
    #[serde(default)]
    pub customer_email: Option<String>,
    /// Optional payment description.
    #[serde(default)]
    pub description: Option<String>,
    /// Arbitrary merchant metadata JSON object.
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    /// Optional intent lifetime in seconds (minimum `60`, defaults to `3600`).
    #[serde(default)]
    pub expires_in_seconds: Option<i64>,
}

/// Request payload for `POST /v1/public/sandbox/checkout` and `POST /v1/portal/sandbox/checkout`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct SandboxCheckoutRequest {
    /// Optional minor-unit amount (defaults to `4200`, i.e., `$42.00`).
    #[serde(default)]
    pub amount_minor: Option<i64>,
    /// Optional ISO 4217 currency code (defaults to `"USD"`).
    #[serde(default)]
    pub currency: Option<String>,
    /// Optional capture method (`AUTOMATIC` or `MANUAL`).
    #[serde(default)]
    pub capture_method: Option<String>,
    /// Alias for `capture_method`.
    #[serde(default)]
    pub capture_mode: Option<String>,
    /// Optional description.
    #[serde(default)]
    pub description: Option<String>,
    /// Optional customer email.
    #[serde(default)]
    pub customer_email: Option<String>,
}

/// Response returned when creating a PaymentIntent (includes one-time `client_secret`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreatePaymentIntentResponse {
    /// Newly created payment intent.
    pub intent: PaymentIntentDto,
    /// One-time hosted checkout `client_secret`.
    pub client_secret: String,
    /// Relative Hosted Checkout URL (`/pay/{intent_id}?secret=...`).
    pub checkout_url: String,
}

/// Query parameters for listing payment intents.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
pub struct PaymentIntentListQuery {
    /// Filter by lifecycle status (e.g. `CAPTURED`, `FAILED`).
    pub status: Option<String>,
    /// Filter by ISO 4217 currency code.
    pub currency: Option<String>,
    /// Filter by upstream PoP provider ID.
    pub provider_id: Option<String>,
    /// Search by intent ID, card last4, or customer email.
    pub search: Option<String>,
    /// Page size (`1..=200`, default `50`).
    pub limit: Option<i64>,
    /// Pagination offset (`>= 0`, default `0`).
    pub offset: Option<i64>,
}

/// Paginated list of payment intents.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaymentIntentListResponse {
    /// Matching payment intents.
    pub items: Vec<PaymentIntentDto>,
    /// Number of returned items in this page.
    pub count: usize,
    /// Applied limit.
    pub limit: i64,
    /// Applied offset.
    pub offset: i64,
}

/// Request payload for `POST /v1/payment_intents/{id}/capture`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct CapturePaymentIntentRequest {
    /// Optional partial/full capture amount in minor units (defaults to remaining capturable amount).
    #[serde(default)]
    pub amount_minor: Option<i64>,
}

/// Request payload for `POST /v1/payment_intents/{id}/void`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct VoidPaymentIntentRequest {
    /// Optional human-readable void reason.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Request payload for `POST /v1/refunds`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreateRefundRequest {
    /// Target captured/partially-captured/partially-refunded payment intent ID.
    pub payment_intent_id: Uuid,
    /// Optional refund amount in minor units (defaults to remaining refundable amount).
    #[serde(default)]
    pub amount_minor: Option<i64>,
    /// Optional refund reason.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Response returned by `POST /v1/refunds`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RefundResponse {
    /// Persisted refund record.
    pub refund: RefundDto,
    /// Updated parent payment intent.
    pub intent: PaymentIntentDto,
}

/// Sanitized public summary returned by `GET /v1/checkout/{intent_id}` (zero sensitive secrets or PAN).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PublicCheckoutIntentDto {
    /// Payment intent ID.
    pub id: Uuid,
    /// Display name of the merchant.
    pub merchant_name: String,
    /// Amount in minor units.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Current intent status.
    pub status: String,
    /// Capture method (`AUTOMATIC` or `MANUAL`).
    pub capture_method: String,
    /// Optional order description.
    pub description: Option<String>,
    /// Attached card brand, if any.
    pub card_brand: Option<String>,
    /// Attached card last 4 digits, if any.
    pub card_last4: Option<String>,
    /// Issuer authorization code, if authorized/captured.
    pub auth_code: Option<String>,
    /// Next action payload (e.g. 3DS challenge), if any.
    pub next_action: Option<serde_json::Value>,
    /// Convenience flag indicating 3DS challenge is required.
    pub three_ds_required: bool,
    /// Canonical decline code, if failed.
    pub failure_code: Option<String>,
    /// Human-readable decline message, if failed.
    pub failure_message: Option<String>,
    /// Environment mode (`"sandbox"`).
    pub environment: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Expiration timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// Optional query params for `GET /v1/checkout/{intent_id}`.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
pub struct CheckoutSecretQuery {
    /// Optional `client_secret` passed as query parameter.
    pub client_secret: Option<String>,
}

/// Request payload for `POST /v1/payment_intents/{id}/confirm`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct ConfirmPaymentIntentRequest {
    /// Hosted checkout `client_secret` (required unless authenticated as Merchant M2M).
    #[serde(default)]
    pub client_secret: Option<String>,
    /// Opaque `vault-proxy` token ID (`tok_...`).
    #[serde(default)]
    pub token_id: Option<String>,
    /// Card BIN (6-8 digits).
    #[serde(default)]
    pub bin: Option<String>,
    /// Card last 4 digits.
    #[serde(default)]
    pub last4: Option<String>,
    /// Card brand (`VISA`, `MASTERCARD`, `AMEX`, `DISCOVER`, `UNKNOWN`).
    #[serde(default)]
    pub brand: Option<String>,
    /// Card expiration month (`1..=12`).
    #[serde(default)]
    pub exp_month: Option<u8>,
    /// Card expiration 4-digit year (`>= 2000`).
    #[serde(default)]
    pub exp_year: Option<u16>,
    /// 3DS2 OTP challenge response when resuming `REQUIRES_ACTION`.
    #[serde(default)]
    pub three_ds_otp: Option<String>,
    /// Optional customer email.
    #[serde(default)]
    pub customer_email: Option<String>,
}

/// Response payload for `POST /v1/payment_intents/{id}/confirm`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ConfirmPaymentIntentResponse {
    /// Updated payment intent.
    pub intent: PaymentIntentDto,
    /// Recorded upstream attempts in ascending order.
    pub attempts: Vec<PaymentAttemptDto>,
}

/// Merchant ledger currency balance summary.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MerchantBalanceDto {
    /// ISO 4217 currency code.
    pub currency: String,
    /// Pending authorized holds in minor units.
    pub pending_minor: i64,
    /// Settled payable balance in minor units.
    pub posted_minor: i64,
    /// Available settled balance in minor units.
    pub available_minor: i64,
}

impl From<MerchantCurrencyBalance> for MerchantBalanceDto {
    fn from(b: MerchantCurrencyBalance) -> Self {
        Self {
            currency: b.currency,
            pending_minor: b.pending_minor,
            posted_minor: b.posted_minor,
            available_minor: b.posted_minor,
        }
    }
}

/// Merchant-facing double-entry ledger entry row.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MerchantLedgerEntryDto {
    /// Entry UUID.
    pub entry_id: Uuid,
    /// Parent journal UUID.
    pub journal_id: Uuid,
    /// Linked payment intent ID, if any.
    pub payment_intent_id: Option<Uuid>,
    /// Journal event type.
    pub event_type: String,
    /// Journal status.
    pub journal_status: String,
    /// Audit description.
    pub description: String,
    /// Account code (`MERCH:{id}:PAYABLE:{ccy}`, etc.).
    pub account_code: String,
    /// Entry direction (`DEBIT` or `CREDIT`).
    pub direction: String,
    /// Positive amount in minor units.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<MerchantLedgerEntryRow> for MerchantLedgerEntryDto {
    fn from(r: MerchantLedgerEntryRow) -> Self {
        Self {
            entry_id: r.entry_id,
            journal_id: r.journal_id.into_uuid(),
            payment_intent_id: r.payment_intent_id.map(|id| id.into_uuid()),
            event_type: r.event_type,
            journal_status: format!("{:?}", r.journal_status).to_uppercase(),
            description: r.description,
            account_code: r.account_code,
            direction: format!("{:?}", r.direction).to_uppercase(),
            amount_minor: r.amount_minor,
            currency: r.currency,
            created_at: r.created_at,
        }
    }
}

/// Pagination query params.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
pub struct PaginationQuery {
    /// Page size (`1..=200`, default `50`).
    pub limit: Option<i64>,
    /// Offset (`>= 0`, default `0`).
    pub offset: Option<i64>,
}

/// Request payload to create a merchant webhook endpoint.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreateWebhookEndpointRequest {
    /// Destination HTTP/HTTPS callback URL.
    pub url: String,
    /// Subscribed event types (defaults to `["*"]`).
    #[serde(default)]
    pub enabled_events: Option<Vec<String>>,
    /// Alias for `enabled_events`.
    #[serde(default)]
    pub events: Option<Vec<String>>,
}

/// Webhook endpoint metadata (never exposes full signing secret after creation).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookEndpointDto {
    /// Endpoint UUID.
    pub id: Uuid,
    /// Owning merchant ID.
    pub merchant_id: Uuid,
    /// Target callback URL.
    pub url: String,
    /// Subscribed event patterns.
    pub enabled_events: Vec<String>,
    /// Active toggle.
    pub is_active: bool,
    /// Masked signing secret prefix (`whsec_...****`).
    pub signing_secret_prefix: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl From<WebhookEndpointRow> for WebhookEndpointDto {
    fn from(row: WebhookEndpointRow) -> Self {
        let prefix: String = row
            .signing_secret_encrypted
            .expose()
            .chars()
            .take(12)
            .collect();
        let masked = format!("{prefix}****");
        Self {
            id: row.id.into_uuid(),
            merchant_id: row.merchant_id.into_uuid(),
            url: row.url,
            enabled_events: row.enabled_events,
            is_active: row.is_active,
            signing_secret_prefix: masked,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Response returned once when creating a webhook endpoint (includes `signing_secret`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreatedWebhookEndpointResponse {
    /// Created webhook endpoint metadata.
    pub endpoint: WebhookEndpointDto,
    /// Plaintext `whsec_...` signing secret (shown once).
    pub signing_secret: String,
}

/// Request payload to enable or disable a webhook endpoint.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ToggleWebhookEndpointRequest {
    /// Desired active status.
    pub is_active: bool,
}

/// Webhook delivery attempt record.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookDeliveryDto {
    /// Delivery record UUID.
    pub id: Uuid,
    /// Associated outbox event ID.
    pub outbox_event_id: Uuid,
    /// Target webhook endpoint ID.
    pub webhook_endpoint_id: Uuid,
    /// 1-based attempt number.
    pub attempt_number: i32,
    /// HTTP status code received, if any.
    pub http_status: Option<i16>,
    /// Truncated response body excerpt.
    pub response_body_excerpt: Option<String>,
    /// Observed latency in milliseconds.
    pub latency_ms: Option<i32>,
    /// Whether the delivery succeeded.
    pub succeeded: bool,
    /// Transport error summary, if any.
    pub error_message: Option<String>,
    /// Attempt timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<WebhookDeliveryRow> for WebhookDeliveryDto {
    fn from(row: WebhookDeliveryRow) -> Self {
        Self {
            id: row.id,
            outbox_event_id: row.outbox_event_id.into_uuid(),
            webhook_endpoint_id: row.webhook_endpoint_id.into_uuid(),
            attempt_number: row.attempt_number,
            http_status: row.http_status,
            response_body_excerpt: row.response_body_excerpt,
            latency_ms: row.latency_ms,
            succeeded: row.succeeded,
            error_message: row.error_message,
            created_at: row.created_at,
        }
    }
}

/// Response returned after manually requeuing a webhook delivery.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookReplayResponse {
    /// Requeued outbox event ID.
    pub outbox_event_id: Uuid,
    /// Status string (`"PENDING"`).
    pub status: String,
}

/// Request payload for `POST /v1/portal/api-keys`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreateApiKeyRequest {
    /// Human-readable key label.
    pub name: String,
    /// Optional permission scopes (defaults to `["payments:read", "payments:write"]`).
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
}

/// Masked API key metadata (never contains plaintext secret or SHA-256 hash).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiKeyDto {
    /// API key ID.
    pub id: Uuid,
    /// Owning merchant tenant ID.
    pub merchant_id: Uuid,
    /// Key label.
    pub name: String,
    /// Masked key prefix (e.g. `sk_test_...****`).
    pub key_prefix: String,
    /// Granted scopes.
    pub scopes: Vec<String>,
    /// Revocation timestamp, if revoked.
    #[serde(with = "time::serde::rfc3339::option")]
    pub revoked_at: Option<OffsetDateTime>,
    /// Last authenticated usage timestamp, if any.
    #[serde(with = "time::serde::rfc3339::option")]
    pub last_used_at: Option<OffsetDateTime>,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<ApiKeyRow> for ApiKeyDto {
    fn from(row: ApiKeyRow) -> Self {
        Self {
            id: row.id.into_uuid(),
            merchant_id: row.merchant_id.into_uuid(),
            name: row.name,
            key_prefix: format!("{}****", row.key_prefix),
            scopes: row.scopes,
            revoked_at: row.revoked_at,
            last_used_at: row.last_used_at,
            created_at: row.created_at,
        }
    }
}

/// Response returned once when creating an API key (includes plaintext `sk_test_...`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreatedApiKeyResponse {
    /// Masked API key metadata.
    pub key: ApiKeyDto,
    /// Plaintext secret (`sk_test_...`) — returned only at creation time.
    pub plaintext_secret: String,
}

/// Time-series bucket for portal overview charts.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TimeSeriesPointDto {
    /// Date bucket (`YYYY-MM-DD`).
    pub bucket: String,
    /// Gross volume in minor units.
    pub gross_volume_minor: i64,
    /// Authorization approval rate percentage.
    pub auth_rate_pct: f64,
    /// Approved count.
    pub approved_count: u64,
    /// Declined count.
    pub declined_count: u64,
}

/// Decline code breakdown entry.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeclineBreakdownDto {
    /// Canonical decline code.
    pub code: String,
    /// Number of failed intents with this code.
    pub count: u64,
}

/// Merchant portal dashboard overview KPIs (`GET /v1/portal/overview`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PortalOverviewResponse {
    /// Primary currency.
    pub currency: String,
    /// Total captured + authorized gross volume in minor units.
    pub gross_volume_minor: i64,
    /// Authorization approval rate percentage.
    pub auth_rate_pct: f64,
    /// Settled net available balance across primary currency in minor units.
    pub net_available_minor: i64,
    /// Pending uncaptured authorized holds in minor units.
    pub pending_auths_minor: i64,
    /// Total intents observed.
    pub total_intents: u64,
    /// Count of approved/captured intents.
    pub approved_count: u64,
    /// Count of failed intents.
    pub declined_count: u64,
    /// Count of `UNKNOWN_PENDING_RECON` intents.
    pub pending_recon_count: u64,
    /// Per-currency ledger balances.
    pub balances: Vec<MerchantBalanceDto>,
    /// Daily volume and auth-rate series.
    pub time_series: Vec<TimeSeriesPointDto>,
    /// Decline reason breakdown.
    pub decline_reasons: Vec<DeclineBreakdownDto>,
    /// Recent payment intents.
    pub recent_payments: Vec<PaymentIntentDto>,
}

/// Merchant configuration summary (`GET /v1/portal/settings` & `/v1/admin/merchants`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MerchantSettingsDto {
    /// Merchant ID.
    pub id: Uuid,
    /// Legal/display name.
    pub name: String,
    /// Unique slug.
    pub slug: String,
    /// Lifecycle status (`ACTIVE`, `SUSPENDED`, `ONBOARDING`).
    pub status: String,
    /// Default currency.
    pub default_currency: String,
    /// Variable fee in basis points.
    pub fee_bps: i32,
    /// Fixed per-transaction fee in minor units.
    pub fee_fixed_minor: i64,
    /// Whether cascading soft-decline PoP failover is enabled.
    pub auto_failover_enabled: bool,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl From<MerchantRow> for MerchantSettingsDto {
    fn from(m: MerchantRow) -> Self {
        Self {
            id: m.id.into_uuid(),
            name: m.name,
            slug: m.slug,
            status: m.status.as_str().to_owned(),
            default_currency: m.default_currency.as_str().to_owned(),
            fee_bps: m.fee_bps,
            fee_fixed_minor: m.fee_fixed_minor,
            auto_failover_enabled: m.auto_failover_enabled,
            created_at: m.created_at,
            updated_at: m.updated_at,
        }
    }
}

/// Request payload for `PATCH /v1/portal/settings`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct UpdateMerchantSettingsRequest {
    /// Updated automatic PoP failover setting.
    pub auto_failover_enabled: bool,
}

/// Request payload for `POST /v1/admin/merchants`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreateMerchantRequest {
    /// Legal/display merchant name.
    pub name: String,
    /// URL-safe unique slug.
    pub slug: String,
    /// Default ISO 4217 currency (defaults to `"USD"`).
    #[serde(default)]
    pub default_currency: Option<String>,
    /// Variable fee in basis points (defaults to `250`).
    #[serde(default)]
    pub fee_bps: Option<i32>,
    /// Fixed fee in minor units (defaults to `30`).
    #[serde(default)]
    pub fee_fixed_minor: Option<i64>,
    /// Auto-failover toggle (defaults to `true`).
    #[serde(default)]
    pub auto_failover_enabled: Option<bool>,
    /// Initial `MERCHANT_OWNER` email.
    pub owner_email: String,
    /// Initial `MERCHANT_OWNER` password (hashed with Argon2id).
    pub owner_password: String,
}

/// Response returned by `POST /v1/admin/merchants`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateMerchantResponse {
    /// Provisioned merchant record.
    pub merchant: MerchantSettingsDto,
    /// Provisioned initial `MERCHANT_OWNER` user.
    pub owner_user: AuthUserDto,
}

/// Request payload for `PATCH /v1/admin/merchants/{id}`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct UpdateMerchantAdminRequest {
    /// Updated variable fee in basis points (`>= 0`).
    #[serde(default)]
    pub fee_bps: Option<i32>,
    /// Updated fixed fee in minor units (`>= 0`).
    #[serde(default)]
    pub fee_fixed_minor: Option<i64>,
    /// Updated status (`ACTIVE`, `SUSPENDED`, `ONBOARDING`).
    #[serde(default)]
    pub status: Option<String>,
    /// Updated auto-failover flag.
    #[serde(default)]
    pub auto_failover_enabled: Option<bool>,
}

/// PoP connector config paired with live Valkey circuit breaker status.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PopConnectorDto {
    /// Config UUID.
    pub id: Uuid,
    /// Stable provider ID (`pop_sim_primary`, etc.).
    pub provider_id: String,
    /// Human-readable name.
    pub display_name: String,
    /// Ascending priority (`1` = primary).
    pub priority: i32,
    /// Supported ISO 4217 currencies.
    pub supported_currencies: Vec<String>,
    /// Enabled flag.
    pub enabled: bool,
    /// Upstream variable cost in basis points.
    pub cost_bps: i32,
    /// Upstream fixed cost in minor units.
    pub cost_fixed_minor: i64,
    /// Live circuit breaker state (`CLOSED`, `OPEN`, `HALF_OPEN`).
    pub circuit_state: String,
    /// Consecutive transport/timeout failure streak.
    pub consecutive_failures: u32,
    /// Timestamp when circuit opened, if `OPEN`.
    #[serde(with = "time::serde::rfc3339::option")]
    pub opened_at: Option<OffsetDateTime>,
    /// Latest sanitized error from circuit breaker, if any.
    pub last_error: Option<String>,
    /// Last config update timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl PopConnectorDto {
    /// Combines a persisted [`PopConfigRow`] with its live [`CircuitBreakerStatus`].
    #[must_use]
    pub fn from_parts(cfg: PopConfigRow, cb: CircuitBreakerStatus) -> Self {
        Self {
            id: cfg.id,
            provider_id: cfg.provider_id,
            display_name: cfg.display_name,
            priority: cfg.priority,
            supported_currencies: cfg.supported_currencies,
            enabled: cfg.enabled,
            cost_bps: cfg.cost_bps,
            cost_fixed_minor: cfg.cost_fixed_minor,
            circuit_state: format!("{:?}", cb.state).to_uppercase(),
            consecutive_failures: cb.consecutive_failures,
            opened_at: cb.opened_at,
            last_error: cb.last_error,
            updated_at: cfg.updated_at,
        }
    }
}

/// Request payload for `PATCH /v1/admin/connectors/{provider_id}`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct UpdatePopConnectorRequest {
    /// Updated priority (`> 0`).
    #[serde(default)]
    pub priority: Option<i32>,
    /// Updated enabled flag.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Updated variable cost in basis points (`>= 0`).
    #[serde(default)]
    pub cost_bps: Option<i32>,
    /// Updated fixed cost in minor units (`>= 0`).
    #[serde(default)]
    pub cost_fixed_minor: Option<i64>,
    /// Updated supported currencies.
    #[serde(default)]
    pub supported_currencies: Option<Vec<String>>,
}

/// Request payload for `POST /v1/admin/connectors/fault-injection`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FaultInjectionRequest {
    /// Target simulator PoP provider ID (`pop_sim_primary` or `pop_sim_backup`).
    pub provider_id: String,
    /// Whether the PoP should return HTTP `503`.
    pub force_503: bool,
}

/// Global trial balance row for one ISO 4217 currency.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TrialBalanceCurrencyDto {
    /// ISO 4217 currency code.
    pub currency: String,
    /// Sum of `DEBIT` entries in minor units.
    pub total_debits_minor: i64,
    /// Sum of `CREDIT` entries in minor units.
    pub total_credits_minor: i64,
    /// Signed difference (`debits - credits`, must be `0`).
    pub variance_minor: i64,
    /// `true` iff `variance_minor == 0`.
    pub is_balanced: bool,
}

impl From<CurrencyTrialBalance> for TrialBalanceCurrencyDto {
    fn from(tb: CurrencyTrialBalance) -> Self {
        Self {
            currency: tb.currency,
            total_debits_minor: tb.total_debits_minor,
            total_credits_minor: tb.total_credits_minor,
            variance_minor: tb.variance_minor,
            is_balanced: tb.is_balanced,
        }
    }
}

/// Rolled-up balance per ledger account group.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AccountGroupBalanceDto {
    /// Account group code (e.g. `SYS:FEE_REVENUE:USD`).
    pub account_group: String,
    /// Account type (`ASSET`, `LIABILITY`, `EQUITY`, `REVENUE`, `EXPENSE`).
    pub account_type: String,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Pending minor units.
    pub pending_minor: i64,
    /// Posted minor units.
    pub posted_minor: i64,
}

impl From<AccountGroupBalance> for AccountGroupBalanceDto {
    fn from(g: AccountGroupBalance) -> Self {
        Self {
            account_group: g.account_group,
            account_type: format!("{:?}", g.account_type).to_uppercase(),
            currency: g.currency,
            pending_minor: g.pending_minor,
            posted_minor: g.posted_minor,
        }
    }
}

/// Global trial balance & account rollup response (`GET /v1/admin/ledger/trial-balance`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TrialBalanceResponse {
    /// `true` iff every currency balances to zero variance.
    pub is_balanced: bool,
    /// Per-currency trial balance rows.
    pub currencies: Vec<TrialBalanceCurrencyDto>,
    /// Rolled-up account group balances.
    pub account_groups: Vec<AccountGroupBalanceDto>,
}

/// Admin ledger journal summary.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LedgerJournalSummaryDto {
    /// Journal ID.
    pub id: Uuid,
    /// Journal idempotency key.
    pub idempotency_key: String,
    /// Linked payment intent ID, if any.
    pub payment_intent_id: Option<Uuid>,
    /// Reversed journal ID, if any.
    pub reverses_journal_id: Option<Uuid>,
    /// Journal event type.
    pub event_type: String,
    /// Journal status.
    pub status: String,
    /// Description.
    pub description: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<LedgerJournalSummary> for LedgerJournalSummaryDto {
    fn from(j: LedgerJournalSummary) -> Self {
        Self {
            id: j.id.into_uuid(),
            idempotency_key: j.idempotency_key,
            payment_intent_id: j.payment_intent_id.map(|id| id.into_uuid()),
            reverses_journal_id: j.reverses_journal_id.map(|id| id.into_uuid()),
            event_type: j.event_type,
            status: format!("{:?}", j.status).to_uppercase(),
            description: j.description,
            created_at: j.created_at,
        }
    }
}

/// Detailed ledger entry leg within a journal.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LedgerEntryDetailDto {
    /// Entry UUID.
    pub id: Uuid,
    /// Parent journal UUID.
    pub journal_id: Uuid,
    /// Account UUID.
    pub account_id: Uuid,
    /// Canonical account code.
    pub account_code: String,
    /// Account group rollup key.
    pub account_group: String,
    /// Account classification.
    pub account_type: String,
    /// `DEBIT` or `CREDIT`.
    pub direction: String,
    /// Positive minor units.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<LedgerEntryDetail> for LedgerEntryDetailDto {
    fn from(e: LedgerEntryDetail) -> Self {
        Self {
            id: e.id,
            journal_id: e.journal_id.into_uuid(),
            account_id: e.account_id.into_uuid(),
            account_code: e.account_code,
            account_group: e.account_group,
            account_type: format!("{:?}", e.account_type).to_uppercase(),
            direction: format!("{:?}", e.direction).to_uppercase(),
            amount_minor: e.amount_minor,
            currency: e.currency,
            created_at: e.created_at,
        }
    }
}

/// Full ledger journal with its constituent double-entry legs.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LedgerJournalWithEntriesDto {
    /// Journal summary.
    pub journal: LedgerJournalSummaryDto,
    /// Double-entry legs.
    pub entries: Vec<LedgerEntryDetailDto>,
}

impl From<LedgerJournalWithEntries> for LedgerJournalWithEntriesDto {
    fn from(j: LedgerJournalWithEntries) -> Self {
        Self {
            journal: j.journal.into(),
            entries: j.entries.into_iter().map(Into::into).collect(),
        }
    }
}

/// Query filters for `GET /v1/admin/ledger/journals`.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
pub struct JournalListQuery {
    /// Filter by merchant UUID.
    pub merchant_id: Option<Uuid>,
    /// Filter by payment intent UUID.
    pub payment_intent_id: Option<Uuid>,
    /// Filter by event type (`AUTH_HOLD`, `CAPTURE`, `REFUND`, etc.).
    pub event_type: Option<String>,
    /// Page size (`1..=200`).
    pub limit: Option<i64>,
    /// Offset (`>= 0`).
    pub offset: Option<i64>,
}

/// Back Office overview KPIs (`GET /v1/admin/overview`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminOverviewResponse {
    /// Global gross merchandise volume in minor units across settled/authorized intents.
    pub global_gmv_minor: i64,
    /// Global authorization rate percentage.
    pub auth_rate_pct: f64,
    /// Net fee margin (`fee_revenue - pop_cost`) in minor units.
    pub net_margin_minor: i64,
    /// Number of active merchants.
    pub active_merchants: u64,
    /// Number of intents stuck in `UNKNOWN_PENDING_RECON`.
    pub open_recon_count: u64,
    /// Number of PoP connectors with an `OPEN` circuit breaker.
    pub open_circuit_breakers: u64,
    /// Whether the global double-entry ledger is balanced across all currencies.
    pub trial_balance_balanced: bool,
    /// Per-currency trial balance rows.
    pub trial_balance: Vec<TrialBalanceCurrencyDto>,
    /// Live PoP connector statuses.
    pub connectors: Vec<PopConnectorDto>,
}

/// Item in the `UNKNOWN_PENDING_RECON` queue (`GET /v1/admin/recon/queue`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReconQueueItemDto {
    /// Payment intent stuck in `UNKNOWN_PENDING_RECON`.
    pub intent: PaymentIntentDto,
    /// Owning merchant display name.
    pub merchant_name: String,
    /// Age in seconds since last update.
    pub age_seconds: i64,
    /// Attempts associated with this intent.
    pub attempts: Vec<PaymentAttemptDto>,
}

/// Request payload for `POST /v1/admin/recon/{intent_id}/resolve`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ResolveReconRequest {
    /// Target resolution (`AUTHORIZED`, `CAPTURED`, `VOIDED`, or `FAILED`).
    pub resolution: String,
    /// Mandatory non-empty operator audit reason note.
    pub reason: String,
    /// Optional incident/support ticket reference.
    #[serde(default)]
    pub ticket_ref: Option<String>,
    /// Upstream processor reference (for `AUTHORIZED`, `CAPTURED`, `VOIDED`).
    #[serde(default)]
    pub pop_reference: Option<String>,
    /// Optional issuer auth code.
    #[serde(default)]
    pub auth_code: Option<String>,
    /// Optional captured amount in minor units (defaults to full intent amount when `CAPTURED`).
    #[serde(default)]
    pub captured_amount_minor: Option<i64>,
    /// Canonical decline code when resolving as `FAILED` (defaults to `PROCESSING_ERROR`).
    #[serde(default)]
    pub decline_code: Option<String>,
}

/// Immutable audit log entry (`GET /v1/admin/audit-logs`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditLogDto {
    /// Audit record UUID.
    pub id: Uuid,
    /// Actor user UUID, if user-initiated.
    pub actor_user_id: Option<Uuid>,
    /// Actor role string.
    pub actor_role: String,
    /// Actor client IP.
    pub actor_ip: Option<String>,
    /// Actor User-Agent.
    pub actor_user_agent: Option<String>,
    /// Canonical action name.
    pub action: String,
    /// Target resource type.
    pub resource_type: String,
    /// Target resource ID.
    pub resource_id: Option<String>,
    /// Structured JSON diff/context.
    pub diff: serde_json::Value,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<AuditLogRow> for AuditLogDto {
    fn from(r: AuditLogRow) -> Self {
        Self {
            id: r.id,
            actor_user_id: r.actor_user_id,
            actor_role: r.actor_role,
            actor_ip: r.actor_ip,
            actor_user_agent: r.actor_user_agent,
            action: r.action,
            resource_type: r.resource_type,
            resource_id: r.resource_id,
            diff: r.diff,
            created_at: r.created_at,
        }
    }
}

/// Query filters for `GET /v1/admin/audit-logs`.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
pub struct AuditLogListQuery {
    /// Filter by action name.
    pub action: Option<String>,
    /// Filter by resource type.
    pub resource_type: Option<String>,
    /// Filter by resource ID.
    pub resource_id: Option<String>,
    /// Page size (`1..=200`).
    pub limit: Option<i64>,
    /// Pagination offset (`>= 0`).
    pub offset: Option<i64>,
}

/// Helper converting a `UserRole` into its canonical uppercase string.
#[must_use]
pub const fn role_as_str(role: UserRole) -> &'static str {
    role.as_str()
}
