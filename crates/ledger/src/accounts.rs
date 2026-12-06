//! Ledger account provisioning and deterministic hot-account shard bucket selection.

use domain::ids::{LedgerAccountId, LedgerJournalId, MerchantId};
use domain::money::Currency;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::error::LedgerError;
use crate::posting::AccountType;

/// Phase 1 sharded bucket labels for hot system revenue, cost, and PoP receivable accounts.
pub const SHARD_BUCKETS: [&str; 4] = ["00", "01", "02", "03"];

/// Deterministically selects one of the Phase 1 shard buckets (`"00"`..`"03"`) for a journal.
#[must_use]
pub fn select_bucket(journal_id: LedgerJournalId) -> &'static str {
    // FNV-1a 64-bit hash over all 16 UUID bytes ensures uniform distribution even for
    // sequential UUIDv7 identifiers created in the same millisecond.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in journal_id.as_uuid().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let idx = usize::try_from(hash % (SHARD_BUCKETS.len() as u64)).unwrap_or(0);
    SHARD_BUCKETS.get(idx).copied().unwrap_or("00")
}

/// Pair of core merchant liability accounts for a single ISO 4217 currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MerchantLedgerAccounts {
    /// `MERCH:{merchant_id}:PENDING:{ccy}` (authorized uncaptured hold liability).
    pub pending_account_id: LedgerAccountId,
    /// `MERCH:{merchant_id}:PAYABLE:{ccy}` (settled merchant payable liability).
    pub payable_account_id: LedgerAccountId,
}

/// Sharded system and acquirer accounts for a single PoP, currency, and bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemLedgerAccounts {
    /// `ACQ:{provider_id}:RECEIVABLE:{ccy}:{bucket}` (asset owed by upstream PoP).
    pub acq_receivable_id: LedgerAccountId,
    /// `SYS:FEE_REVENUE:{ccy}:{bucket}` (gateway processing fee revenue).
    pub fee_revenue_id: LedgerAccountId,
    /// `SYS:POP_COST:{ccy}:{bucket}` (upstream PoP processing cost expense).
    pub pop_cost_id: LedgerAccountId,
}

async fn ensure_account(
    tx: &mut Transaction<'_, Postgres>,
    merchant_id: Option<MerchantId>,
    account_group: &str,
    code: &str,
    account_type: AccountType,
    currency: Currency,
    allow_negative: bool,
) -> Result<LedgerAccountId, LedgerError> {
    // Lock-free fast path: when the account and its ledger_balances row already exist
    // (the common case for seeded system accounts and existing merchant accounts),
    // return immediately without taking ON CONFLICT index locks.
    if let Some(existing) = sqlx::query!(
        r#"
        SELECT
            la.id,
            EXISTS (
                SELECT 1
                FROM ledger_balances lb
                WHERE lb.account_id = la.id
            ) AS "has_balance!"
        FROM ledger_accounts la
        WHERE la.code = $1
        "#,
        code
    )
    .fetch_optional(&mut **tx)
    .await?
    {
        if existing.has_balance {
            return Ok(LedgerAccountId::from_uuid(existing.id));
        }

        sqlx::query!(
            r#"
            INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
            VALUES ($1, 0, 0, 0)
            ON CONFLICT (account_id) DO NOTHING
            "#,
            existing.id
        )
        .execute(&mut **tx)
        .await?;

        return Ok(LedgerAccountId::from_uuid(existing.id));
    }

    let new_id = Uuid::now_v7();
    let merchant_uuid = merchant_id.map(MerchantId::into_uuid);

    sqlx::query!(
        r#"
        INSERT INTO ledger_accounts (
            id, merchant_id, account_group, code, account_type, currency, allow_negative
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (code) DO NOTHING
        "#,
        new_id,
        merchant_uuid,
        account_group,
        code,
        account_type as AccountType,
        currency.as_str(),
        allow_negative
    )
    .execute(&mut **tx)
    .await?;

    let row = sqlx::query!(
        r#"
        SELECT
            la.id,
            EXISTS (
                SELECT 1
                FROM ledger_balances lb
                WHERE lb.account_id = la.id
            ) AS "has_balance!"
        FROM ledger_accounts la
        WHERE la.code = $1
        "#,
        code
    )
    .fetch_one(&mut **tx)
    .await?;

    if !row.has_balance {
        sqlx::query!(
            r#"
            INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
            VALUES ($1, 0, 0, 0)
            ON CONFLICT (account_id) DO NOTHING
            "#,
            row.id
        )
        .execute(&mut **tx)
        .await?;
    }

    Ok(LedgerAccountId::from_uuid(row.id))
}

/// Idempotently creates and returns `MERCH:{id}:PENDING:{ccy}` and `MERCH:{id}:PAYABLE:{ccy}`
/// along with their `ledger_balances` rows.
pub async fn ensure_merchant_accounts(
    tx: &mut Transaction<'_, Postgres>,
    merchant_id: MerchantId,
    currency: Currency,
) -> Result<MerchantLedgerAccounts, LedgerError> {
    let ccy = currency.as_str();
    let pending_code = format!("MERCH:{merchant_id}:PENDING:{ccy}");
    let payable_code = format!("MERCH:{merchant_id}:PAYABLE:{ccy}");

    let pending_account_id = ensure_account(
        tx,
        Some(merchant_id),
        &pending_code,
        &pending_code,
        AccountType::Liability,
        currency,
        false,
    )
    .await?;

    let payable_account_id = ensure_account(
        tx,
        Some(merchant_id),
        &payable_code,
        &payable_code,
        AccountType::Liability,
        currency,
        false,
    )
    .await?;

    Ok(MerchantLedgerAccounts {
        pending_account_id,
        payable_account_id,
    })
}

/// Idempotently resolves (creating if absent) sharded system and PoP receivable accounts
/// for a given `provider_id`, `currency`, and `bucket`.
pub async fn resolve_system_accounts(
    tx: &mut Transaction<'_, Postgres>,
    provider_id: &str,
    currency: Currency,
    bucket: &str,
) -> Result<SystemLedgerAccounts, LedgerError> {
    let provider_trimmed = provider_id.trim();
    if provider_trimmed.is_empty() {
        return Err(LedgerError::InvalidInput(
            "provider_id must not be empty".to_owned(),
        ));
    }
    let bucket_trimmed = bucket.trim();
    if bucket_trimmed.is_empty() {
        return Err(LedgerError::InvalidInput(
            "bucket must not be empty".to_owned(),
        ));
    }

    let ccy = currency.as_str();
    let acq_group = format!("ACQ:{provider_trimmed}:RECEIVABLE:{ccy}");
    let acq_code = format!("{acq_group}:{bucket_trimmed}");

    let fee_group = format!("SYS:FEE_REVENUE:{ccy}");
    let fee_code = format!("{fee_group}:{bucket_trimmed}");

    let cost_group = format!("SYS:POP_COST:{ccy}");
    let cost_code = format!("{cost_group}:{bucket_trimmed}");

    let acq_receivable_id = ensure_account(
        tx,
        None,
        &acq_group,
        &acq_code,
        AccountType::Asset,
        currency,
        false,
    )
    .await?;

    let fee_revenue_id = ensure_account(
        tx,
        None,
        &fee_group,
        &fee_code,
        AccountType::Revenue,
        currency,
        false,
    )
    .await?;

    let pop_cost_id = ensure_account(
        tx,
        None,
        &cost_group,
        &cost_code,
        AccountType::Expense,
        currency,
        false,
    )
    .await?;

    Ok(SystemLedgerAccounts {
        acq_receivable_id,
        fee_revenue_id,
        pop_cost_id,
    })
}

/// Idempotently ensures and returns `SYS:SUSPENSE:{ccy}` (`allow_negative = true`).
pub async fn ensure_suspense_account(
    tx: &mut Transaction<'_, Postgres>,
    currency: Currency,
) -> Result<LedgerAccountId, LedgerError> {
    let code = format!("SYS:SUSPENSE:{}", currency.as_str());
    ensure_account(tx, None, &code, &code, AccountType::Asset, currency, true).await
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn select_bucket_is_deterministic_and_distributed() {
        let mut seen = HashSet::new();
        for _ in 0..64 {
            let id = LedgerJournalId::new();
            let b1 = select_bucket(id);
            let b2 = select_bucket(id);
            assert_eq!(b1, b2);
            assert!(SHARD_BUCKETS.contains(&b1));
            seen.insert(b1);
        }
        assert_eq!(seen.len(), SHARD_BUCKETS.len());
    }
}
