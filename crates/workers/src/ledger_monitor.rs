//! Continuous double-entry ledger trial-balance integrity monitor.

use std::sync::atomic::{AtomicBool, Ordering};

use ledger::verify_global_trial_balance;
use sqlx::PgPool;

use crate::WorkerError;

/// Queries the global double-entry trial balance across all currencies and updates `healthy_flag`.
///
/// Sets `healthy_flag` to `true` iff every currency has `is_balanced == true` (`variance_minor == 0`).
pub async fn run_ledger_integrity_check(
    pool: &PgPool,
    healthy_flag: &AtomicBool,
) -> Result<bool, WorkerError> {
    let balances = match verify_global_trial_balance(pool).await {
        Ok(rows) => rows,
        Err(err) => {
            healthy_flag.store(false, Ordering::SeqCst);
            tracing::error!(
                error = %err,
                "LEDGER INTEGRITY ALERT: failed to query global trial balance"
            );
            return Err(WorkerError::Ledger(err));
        }
    };

    let mut all_balanced = true;
    for row in &balances {
        if !row.is_balanced || row.variance_minor != 0 {
            all_balanced = false;
            tracing::error!(
                currency = %row.currency,
                total_debits_minor = row.total_debits_minor,
                total_credits_minor = row.total_credits_minor,
                variance_minor = row.variance_minor,
                "LEDGER INTEGRITY ALERT: double-entry trial balance variance detected"
            );
        }
    }

    healthy_flag.store(all_balanced, Ordering::SeqCst);

    if all_balanced {
        tracing::debug!(
            currency_count = balances.len(),
            "global ledger trial balance verified healthy"
        );
    }

    Ok(all_balanced)
}
