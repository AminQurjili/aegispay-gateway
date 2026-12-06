//! Trial-balance verification, merchant balance summaries, and paginated journal/entry queries.

use domain::ids::{LedgerAccountId, LedgerJournalId, MerchantId, PaymentIntentId};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::LedgerError;
use crate::posting::{AccountType, EntryDirection, JournalStatus};

const DEFAULT_PAGE_LIMIT: i64 = 50;
const MAX_PAGE_LIMIT: i64 = 200;

fn normalize_pagination(limit: i64, offset: i64) -> (i64, i64) {
    let clamped_limit = if limit <= 0 {
        DEFAULT_PAGE_LIMIT
    } else {
        limit.min(MAX_PAGE_LIMIT)
    };
    let clamped_offset = offset.max(0);
    (clamped_limit, clamped_offset)
}

/// Global double-entry trial balance check for one ISO 4217 currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyTrialBalance {
    /// ISO 4217 3-letter currency code.
    pub currency: String,
    /// Total sum of all `DEBIT` entries in minor units.
    pub total_debits_minor: i64,
    /// Total sum of all `CREDIT` entries in minor units.
    pub total_credits_minor: i64,
    /// Signed difference (`total_debits_minor - total_credits_minor`).
    pub variance_minor: i64,
    /// `true` iff `variance_minor == 0`.
    pub is_balanced: bool,
}

/// Computes the global trial balance across every `ledger_entries` row grouped by currency.
pub async fn verify_global_trial_balance(
    pool: &PgPool,
) -> Result<Vec<CurrencyTrialBalance>, LedgerError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            currency::text AS "currency!",
            COALESCE(SUM(CASE WHEN direction = 'DEBIT' THEN amount_minor ELSE 0 END), 0)::BIGINT AS "total_debits_minor!",
            COALESCE(SUM(CASE WHEN direction = 'CREDIT' THEN amount_minor ELSE 0 END), 0)::BIGINT AS "total_credits_minor!"
        FROM ledger_entries
        GROUP BY currency
        ORDER BY currency ASC
        "#
    )
    .fetch_all(pool)
    .await?;

    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let variance_minor = row
            .total_debits_minor
            .checked_sub(row.total_credits_minor)
            .ok_or(LedgerError::ArithmeticOverflow)?;
        result.push(CurrencyTrialBalance {
            currency: row.currency.trim().to_owned(),
            total_debits_minor: row.total_debits_minor,
            total_credits_minor: row.total_credits_minor,
            variance_minor,
            is_balanced: variance_minor == 0,
        });
    }
    Ok(result)
}

/// Merchant pending vs. posted balance summary for one ISO 4217 currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MerchantCurrencyBalance {
    /// ISO 4217 3-letter currency code.
    pub currency: String,
    /// Authorized uncaptured funds (`MERCH:{id}:PENDING:{ccy}`).
    pub pending_minor: i64,
    /// Settled funds owed to merchant (`MERCH:{id}:PAYABLE:{ccy}`).
    pub posted_minor: i64,
}

/// Returns a merchant's pending and posted balances grouped by currency.
pub async fn get_merchant_balances(
    pool: &PgPool,
    merchant_id: MerchantId,
) -> Result<Vec<MerchantCurrencyBalance>, LedgerError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            la.currency::text AS "currency!",
            COALESCE(SUM(CASE WHEN la.code LIKE '%:PENDING:%' THEN lb.pending_minor ELSE 0 END), 0)::BIGINT AS "pending_minor!",
            COALESCE(SUM(CASE WHEN la.code LIKE '%:PAYABLE:%' THEN lb.posted_minor ELSE 0 END), 0)::BIGINT AS "posted_minor!"
        FROM ledger_accounts la
        JOIN ledger_balances lb ON lb.account_id = la.id
        WHERE la.merchant_id = $1
        GROUP BY la.currency
        ORDER BY la.currency ASC
        "#,
        merchant_id.into_uuid()
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| MerchantCurrencyBalance {
            currency: row.currency.trim().to_owned(),
            pending_minor: row.pending_minor,
            posted_minor: row.posted_minor,
        })
        .collect())
}

/// Filter and pagination options for [`list_journals`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JournalFilter {
    /// Restrict to journals touching at least one account owned by this merchant.
    pub merchant_id: Option<MerchantId>,
    /// Restrict to journals linked to a specific payment intent.
    pub payment_intent_id: Option<PaymentIntentId>,
    /// Restrict by `event_type` (`AUTH_HOLD`, `AUTH_RELEASE`, `AUTH_VOID`, `CAPTURE`, `REFUND`, `RECON_ADJ`).
    pub event_type: Option<String>,
    /// Restrict by journal status (`PENDING`, `POSTED`, `VOIDED`).
    pub status: Option<JournalStatus>,
    /// Maximum number of journals to return (`1..=200`, defaults to `50` if `<= 0`).
    pub limit: i64,
    /// Zero-based pagination offset.
    pub offset: i64,
}

/// Summary row for a ledger journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerJournalSummary {
    /// Journal identifier.
    pub id: LedgerJournalId,
    /// Idempotency key recorded on the journal.
    pub idempotency_key: String,
    /// Linked payment intent, if any.
    pub payment_intent_id: Option<PaymentIntentId>,
    /// Reversed journal identifier, if any.
    pub reverses_journal_id: Option<LedgerJournalId>,
    /// Event type (`AUTH_HOLD`, `CAPTURE`, `REFUND`, etc.).
    pub event_type: String,
    /// Journal status (`PENDING`, `POSTED`, `VOIDED`).
    pub status: JournalStatus,
    /// Audit description.
    pub description: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// Individual ledger entry joined with its account metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntryDetail {
    /// Entry identifier.
    pub id: Uuid,
    /// Parent journal identifier.
    pub journal_id: LedgerJournalId,
    /// Ledger account identifier.
    pub account_id: LedgerAccountId,
    /// Canonical account code (e.g. `SYS:FEE_REVENUE:USD:00`).
    pub account_code: String,
    /// Account group rollup key (e.g. `SYS:FEE_REVENUE:USD`).
    pub account_group: String,
    /// Account classification.
    pub account_type: AccountType,
    /// Entry direction (`DEBIT` or `CREDIT`).
    pub direction: EntryDirection,
    /// Strictly positive minor-unit amount.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// Full ledger journal along with all its constituent double-entry legs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerJournalWithEntries {
    /// Journal header.
    pub journal: LedgerJournalSummary,
    /// All double-entry legs belonging to this journal.
    pub entries: Vec<LedgerEntryDetail>,
}

/// Paginated list of ledger journals ordered newest-first.
pub async fn list_journals(
    pool: &PgPool,
    filter: &JournalFilter,
) -> Result<Vec<LedgerJournalSummary>, LedgerError> {
    let (limit, offset) = normalize_pagination(filter.limit, filter.offset);
    let merchant_uuid = filter.merchant_id.map(MerchantId::into_uuid);
    let intent_uuid = filter.payment_intent_id.map(PaymentIntentId::into_uuid);
    let event_type = filter.event_type.as_deref();
    let status = filter.status;

    let rows = sqlx::query!(
        r#"
        SELECT
            lj.id,
            lj.idempotency_key,
            lj.payment_intent_id,
            lj.reverses_journal_id,
            lj.event_type,
            lj.status AS "status: JournalStatus",
            lj.description,
            lj.created_at
        FROM ledger_journals lj
        WHERE ($1::uuid IS NULL OR EXISTS (
            SELECT 1
            FROM ledger_entries le
            JOIN ledger_accounts la ON la.id = le.account_id
            WHERE le.journal_id = lj.id
              AND la.merchant_id = $1
        ))
        AND ($2::uuid IS NULL OR lj.payment_intent_id = $2)
        AND ($3::text IS NULL OR lj.event_type = $3)
        AND ($4::journal_status IS NULL OR lj.status = $4)
        ORDER BY lj.created_at DESC, lj.id DESC
        LIMIT $5 OFFSET $6
        "#,
        merchant_uuid,
        intent_uuid,
        event_type,
        status as Option<JournalStatus>,
        limit,
        offset
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| LedgerJournalSummary {
            id: LedgerJournalId::from_uuid(row.id),
            idempotency_key: row.idempotency_key,
            payment_intent_id: row.payment_intent_id.map(PaymentIntentId::from_uuid),
            reverses_journal_id: row.reverses_journal_id.map(LedgerJournalId::from_uuid),
            event_type: row.event_type,
            status: row.status,
            description: row.description,
            created_at: row.created_at,
        })
        .collect())
}

/// Fetches a single ledger journal and all of its entries, or `None` if not found.
pub async fn get_journal_with_entries(
    pool: &PgPool,
    journal_id: LedgerJournalId,
) -> Result<Option<LedgerJournalWithEntries>, LedgerError> {
    let journal_uuid = journal_id.into_uuid();
    let Some(journal_row) = sqlx::query!(
        r#"
        SELECT
            id,
            idempotency_key,
            payment_intent_id,
            reverses_journal_id,
            event_type,
            status AS "status: JournalStatus",
            description,
            created_at
        FROM ledger_journals
        WHERE id = $1
        "#,
        journal_uuid
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let entry_rows = sqlx::query!(
        r#"
        SELECT
            le.id,
            le.journal_id,
            le.account_id,
            la.code AS account_code,
            la.account_group,
            la.account_type AS "account_type: AccountType",
            le.direction AS "direction: EntryDirection",
            le.amount_minor,
            le.currency::text AS "currency!",
            le.created_at
        FROM ledger_entries le
        JOIN ledger_accounts la ON la.id = le.account_id
        WHERE le.journal_id = $1
        ORDER BY le.created_at ASC, le.id ASC
        "#,
        journal_uuid
    )
    .fetch_all(pool)
    .await?;

    let entries = entry_rows
        .into_iter()
        .map(|row| LedgerEntryDetail {
            id: row.id,
            journal_id: LedgerJournalId::from_uuid(row.journal_id),
            account_id: LedgerAccountId::from_uuid(row.account_id),
            account_code: row.account_code,
            account_group: row.account_group,
            account_type: row.account_type,
            direction: row.direction,
            amount_minor: row.amount_minor,
            currency: row.currency.trim().to_owned(),
            created_at: row.created_at,
        })
        .collect();

    Ok(Some(LedgerJournalWithEntries {
        journal: LedgerJournalSummary {
            id: LedgerJournalId::from_uuid(journal_row.id),
            idempotency_key: journal_row.idempotency_key,
            payment_intent_id: journal_row
                .payment_intent_id
                .map(PaymentIntentId::from_uuid),
            reverses_journal_id: journal_row
                .reverses_journal_id
                .map(LedgerJournalId::from_uuid),
            event_type: journal_row.event_type,
            status: journal_row.status,
            description: journal_row.description,
            created_at: journal_row.created_at,
        },
        entries,
    }))
}

/// Merchant-facing ledger entry row with parent journal context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MerchantLedgerEntryRow {
    /// Entry identifier.
    pub entry_id: Uuid,
    /// Parent journal identifier.
    pub journal_id: LedgerJournalId,
    /// Linked payment intent, if any.
    pub payment_intent_id: Option<PaymentIntentId>,
    /// Journal event type (`AUTH_HOLD`, `CAPTURE`, `REFUND`, etc.).
    pub event_type: String,
    /// Journal status (`PENDING`, `POSTED`, `VOIDED`).
    pub journal_status: JournalStatus,
    /// Journal description.
    pub description: String,
    /// Merchant account code (`MERCH:{id}:PENDING:{ccy}` or `MERCH:{id}:PAYABLE:{ccy}`).
    pub account_code: String,
    /// Entry direction (`DEBIT` or `CREDIT`).
    pub direction: EntryDirection,
    /// Strictly positive minor-unit amount.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Creation timestamp.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// Returns paginated ledger entries belonging to a merchant's accounts, newest first.
pub async fn list_merchant_entries(
    pool: &PgPool,
    merchant_id: MerchantId,
    limit: i64,
    offset: i64,
) -> Result<Vec<MerchantLedgerEntryRow>, LedgerError> {
    let (clamped_limit, clamped_offset) = normalize_pagination(limit, offset);
    let rows = sqlx::query!(
        r#"
        SELECT
            le.id AS entry_id,
            le.journal_id,
            lj.payment_intent_id,
            lj.event_type,
            lj.status AS "journal_status: JournalStatus",
            lj.description,
            la.code AS account_code,
            le.direction AS "direction: EntryDirection",
            le.amount_minor,
            le.currency::text AS "currency!",
            le.created_at
        FROM ledger_entries le
        JOIN ledger_accounts la ON la.id = le.account_id
        JOIN ledger_journals lj ON lj.id = le.journal_id
        WHERE la.merchant_id = $1
        ORDER BY le.created_at DESC, le.id DESC
        LIMIT $2 OFFSET $3
        "#,
        merchant_id.into_uuid(),
        clamped_limit,
        clamped_offset
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| MerchantLedgerEntryRow {
            entry_id: row.entry_id,
            journal_id: LedgerJournalId::from_uuid(row.journal_id),
            payment_intent_id: row.payment_intent_id.map(PaymentIntentId::from_uuid),
            event_type: row.event_type,
            journal_status: row.journal_status,
            description: row.description,
            account_code: row.account_code,
            direction: row.direction,
            amount_minor: row.amount_minor,
            currency: row.currency.trim().to_owned(),
            created_at: row.created_at,
        })
        .collect())
}

/// Rolled-up balance across sharded buckets by `account_group` for Back Office reporting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGroupBalance {
    /// Rollup group (e.g. `SYS:FEE_REVENUE:USD` or `ACQ:pop_sim_primary:RECEIVABLE:USD`).
    pub account_group: String,
    /// Account classification.
    pub account_type: AccountType,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Sum of `pending_minor` across all buckets in the group.
    pub pending_minor: i64,
    /// Sum of `posted_minor` across all buckets in the group.
    pub posted_minor: i64,
}

/// Aggregates `ledger_balances` across sharded buckets by `account_group`.
pub async fn list_account_group_balances(
    pool: &PgPool,
    currency: Option<&str>,
) -> Result<Vec<AccountGroupBalance>, LedgerError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            la.account_group,
            la.account_type AS "account_type: AccountType",
            la.currency::text AS "currency!",
            COALESCE(SUM(lb.pending_minor), 0)::BIGINT AS "pending_minor!",
            COALESCE(SUM(lb.posted_minor), 0)::BIGINT AS "posted_minor!"
        FROM ledger_accounts la
        JOIN ledger_balances lb ON lb.account_id = la.id
        WHERE ($1::text IS NULL OR la.currency = $1)
        GROUP BY la.account_group, la.account_type, la.currency
        ORDER BY la.currency ASC, la.account_group ASC
        "#,
        currency
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| AccountGroupBalance {
            account_group: row.account_group,
            account_type: row.account_type,
            currency: row.currency.trim().to_owned(),
            pending_minor: row.pending_minor,
            posted_minor: row.posted_minor,
        })
        .collect())
}
