//! Double-entry journal validation, lock-ordered balance updates, and atomic posting.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::str::FromStr;

use domain::ids::{LedgerAccountId, LedgerJournalId, PaymentIntentId};
use domain::money::{Currency, PositiveMinorUnits};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::error::LedgerError;

/// Accounting classification of a ledger account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "account_type", rename_all = "SCREAMING_SNAKE_CASE")]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AccountType {
    /// Asset account (normal balance: DEBIT).
    Asset,
    /// Liability account (normal balance: CREDIT).
    Liability,
    /// Equity account (normal balance: CREDIT).
    Equity,
    /// Revenue account (normal balance: CREDIT).
    Revenue,
    /// Expense account (normal balance: DEBIT).
    Expense,
}

impl AccountType {
    /// Returns the signed balance delta for an entry leg according to normal-balance rules.
    ///
    /// - `ASSET` & `EXPENSE` increase on `DEBIT` (`+amount`) and decrease on `CREDIT` (`-amount`).
    /// - `LIABILITY`, `EQUITY` & `REVENUE` increase on `CREDIT` (`+amount`) and decrease on `DEBIT` (`-amount`).
    #[must_use]
    pub const fn signed_delta(self, direction: EntryDirection, amount: PositiveMinorUnits) -> i128 {
        let magnitude = amount.get() as i128;
        match (self, direction) {
            (Self::Asset | Self::Expense, EntryDirection::Debit)
            | (Self::Liability | Self::Equity | Self::Revenue, EntryDirection::Credit) => magnitude,
            (Self::Asset | Self::Expense, EntryDirection::Credit)
            | (Self::Liability | Self::Equity | Self::Revenue, EntryDirection::Debit) => -magnitude,
        }
    }
}

/// Direction of an individual double-entry ledger leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "entry_direction", rename_all = "SCREAMING_SNAKE_CASE")]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EntryDirection {
    /// Debit leg.
    Debit,
    /// Credit leg.
    Credit,
}

/// Lifecycle status of a ledger journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "journal_status", rename_all = "SCREAMING_SNAKE_CASE")]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JournalStatus {
    /// Memo/hold journal affecting `pending_minor`.
    Pending,
    /// Settled journal affecting `posted_minor`.
    Posted,
    /// Voided journal that leaves balances unchanged.
    Voided,
}

/// Business event that produced a ledger journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JournalEventType {
    /// Authorization memo hold (`PENDING`).
    AuthHold,
    /// Release of an authorization hold upon capture (`PENDING`).
    AuthRelease,
    /// Explicit void of an authorization hold (`PENDING`).
    AuthVoid,
    /// Settlement capture (`POSTED`).
    Capture,
    /// Full or partial refund (`POSTED`).
    Refund,
    /// Reconciliation adjustment (`POSTED`).
    ReconAdj,
}

impl JournalEventType {
    /// Returns the canonical uppercase database string for `ledger_journals.event_type`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthHold => "AUTH_HOLD",
            Self::AuthRelease => "AUTH_RELEASE",
            Self::AuthVoid => "AUTH_VOID",
            Self::Capture => "CAPTURE",
            Self::Refund => "REFUND",
            Self::ReconAdj => "RECON_ADJ",
        }
    }
}

impl fmt::Display for JournalEventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JournalEventType {
    type Err = LedgerError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "AUTH_HOLD" => Ok(Self::AuthHold),
            "AUTH_RELEASE" => Ok(Self::AuthRelease),
            "AUTH_VOID" => Ok(Self::AuthVoid),
            "CAPTURE" => Ok(Self::Capture),
            "REFUND" => Ok(Self::Refund),
            "RECON_ADJ" => Ok(Self::ReconAdj),
            _ => Err(LedgerError::InvalidPersistedValue(format!(
                "unknown journal event_type: {s}"
            ))),
        }
    }
}

/// Single debit or credit leg belonging to a [`JournalDraft`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryLeg {
    /// Target ledger account identifier.
    pub account_id: LedgerAccountId,
    /// Debit or credit direction.
    pub direction: EntryDirection,
    /// Strictly positive minor-unit amount (`> 0`).
    pub amount: PositiveMinorUnits,
    /// ISO 4217 currency of this leg.
    pub currency: Currency,
}

/// Complete, pre-commit double-entry journal draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalDraft {
    /// Deterministic or newly generated journal identifier.
    pub id: LedgerJournalId,
    /// Caller-supplied idempotency key (`ledger_journals.idempotency_key`).
    pub idempotency_key: String,
    /// Optional payment intent associated with this journal.
    pub payment_intent_id: Option<PaymentIntentId>,
    /// Optional prior journal reversed by this entry.
    pub reverses_journal_id: Option<LedgerJournalId>,
    /// Business event type.
    pub event_type: JournalEventType,
    /// Journal posting status (`PENDING` updates `pending_minor`; `POSTED` updates `posted_minor`).
    pub status: JournalStatus,
    /// Human-readable audit description.
    pub description: String,
    /// Double-entry legs (`legs.len() >= 2`, balanced per currency).
    pub legs: Vec<EntryLeg>,
}

/// Validates a [`JournalDraft`] in memory before executing any SQL statements.
///
/// Checks:
/// - `idempotency_key` is non-empty
/// - `legs.len() >= 2`
/// - Per-currency $\sum \text{DEBIT} == \sum \text{CREDIT}$ using checked `i128` arithmetic
pub fn validate_journal_draft(draft: &JournalDraft) -> Result<(), LedgerError> {
    if draft.idempotency_key.trim().is_empty() {
        return Err(LedgerError::InvalidInput(
            "journal idempotency_key must not be empty".to_owned(),
        ));
    }

    if draft.legs.len() < 2 {
        return Err(LedgerError::TooFewLegs {
            count: draft.legs.len(),
        });
    }

    let mut sums_by_currency: BTreeMap<Currency, (i128, i128)> = BTreeMap::new();
    for leg in &draft.legs {
        let entry = sums_by_currency
            .entry(leg.currency)
            .or_insert((0_i128, 0_i128));
        let amount = i128::from(leg.amount.get());
        match leg.direction {
            EntryDirection::Debit => {
                entry.0 = entry
                    .0
                    .checked_add(amount)
                    .ok_or(LedgerError::ArithmeticOverflow)?;
            }
            EntryDirection::Credit => {
                entry.1 = entry
                    .1
                    .checked_add(amount)
                    .ok_or(LedgerError::ArithmeticOverflow)?;
            }
        }
    }

    for (currency, (debit_sum, credit_sum)) in sums_by_currency {
        if debit_sum != credit_sum {
            return Err(LedgerError::UnbalancedJournal {
                currency,
                debit_sum,
                credit_sum,
            });
        }
    }

    Ok(())
}

struct LockedAccountState {
    pending_minor: i64,
    posted_minor: i64,
    account_type: AccountType,
    currency: Currency,
    allow_negative: bool,
    code: String,
}

fn is_refund_negative_exempt(code: &str) -> bool {
    (code.starts_with("ACQ:") && code.contains(":RECEIVABLE:"))
        || (code.starts_with("MERCH:") && code.contains(":PAYABLE:"))
}

/// Atomically validates, lock-orders, posts, and updates balances for a double-entry journal.
///
/// Callers MUST pass an active PostgreSQL transaction so PaymentIntent updates, ledger journals,
/// and outbox events commit atomically.
pub async fn post_journal(
    tx: &mut Transaction<'_, Postgres>,
    draft: JournalDraft,
) -> Result<LedgerJournalId, LedgerError> {
    validate_journal_draft(&draft)?;

    // Fast-path idempotency check before acquiring row locks.
    if let Some(existing) = sqlx::query!(
        r#"
        SELECT id
        FROM ledger_journals
        WHERE idempotency_key = $1
        "#,
        &draft.idempotency_key
    )
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(LedgerJournalId::from_uuid(existing.id));
    }

    // Deduplicate and sort participating account_ids ascending to prevent deadlocks.
    let mut sorted_account_ids: Vec<Uuid> = draft
        .legs
        .iter()
        .map(|leg| leg.account_id.into_uuid())
        .collect();
    sorted_account_ids.sort_unstable();
    sorted_account_ids.dedup();

    let locked_rows = sqlx::query!(
        r#"
        SELECT
            lb.account_id,
            lb.pending_minor,
            lb.posted_minor,
            la.account_type AS "account_type: AccountType",
            la.currency,
            la.allow_negative,
            la.code
        FROM ledger_balances lb
        JOIN ledger_accounts la ON la.id = lb.account_id
        WHERE lb.account_id = ANY($1)
        ORDER BY lb.account_id ASC
        FOR UPDATE OF lb
        "#,
        &sorted_account_ids
    )
    .fetch_all(&mut **tx)
    .await?;

    let mut account_states: HashMap<Uuid, LockedAccountState> =
        HashMap::with_capacity(locked_rows.len());
    for row in locked_rows {
        let currency = row
            .currency
            .trim()
            .parse::<Currency>()
            .map_err(|err| LedgerError::InvalidPersistedValue(err.to_string()))?;
        account_states.insert(
            row.account_id,
            LockedAccountState {
                pending_minor: row.pending_minor,
                posted_minor: row.posted_minor,
                account_type: row.account_type,
                currency,
                allow_negative: row.allow_negative,
                code: row.code,
            },
        );
    }

    // Verify all legs reference valid accounts with matching currencies, and compute net deltas.
    let mut deltas_by_account: BTreeMap<Uuid, i128> = BTreeMap::new();
    for leg in &draft.legs {
        let acct_uuid = leg.account_id.into_uuid();
        let Some(state) = account_states.get(&acct_uuid) else {
            return Err(LedgerError::AccountNotFound {
                account_id: leg.account_id,
            });
        };

        if state.currency != leg.currency {
            return Err(LedgerError::CurrencyMismatch {
                account_id: leg.account_id,
                account_currency: state.currency,
                leg_currency: leg.currency,
            });
        }

        let leg_delta = state.account_type.signed_delta(leg.direction, leg.amount);
        let acc_delta = deltas_by_account.entry(acct_uuid).or_insert(0_i128);
        *acc_delta = acc_delta
            .checked_add(leg_delta)
            .ok_or(LedgerError::ArithmeticOverflow)?;
    }

    // Validate allow_negative constraints and prepare i64 balance updates.
    let mut balance_updates: Vec<(Uuid, i64)> = Vec::with_capacity(deltas_by_account.len());
    for (acct_uuid, delta_i128) in &deltas_by_account {
        let Some(state) = account_states.get(acct_uuid) else {
            return Err(LedgerError::AccountNotFound {
                account_id: LedgerAccountId::from_uuid(*acct_uuid),
            });
        };
        let delta_i64 = i64::try_from(*delta_i128).map_err(|_| LedgerError::ArithmeticOverflow)?;

        match draft.status {
            JournalStatus::Pending => {
                let new_pending = i128::from(state.pending_minor)
                    .checked_add(*delta_i128)
                    .ok_or(LedgerError::ArithmeticOverflow)?;
                let _ = i64::try_from(new_pending).map_err(|_| LedgerError::ArithmeticOverflow)?;
                if *delta_i128 < 0 && !state.allow_negative && new_pending < 0 {
                    return Err(LedgerError::InsufficientBalance {
                        account_id: LedgerAccountId::from_uuid(*acct_uuid),
                        account_code: state.code.clone(),
                        current_minor: state.pending_minor,
                        delta_minor: delta_i64,
                    });
                }
            }
            JournalStatus::Posted => {
                let new_posted = i128::from(state.posted_minor)
                    .checked_add(*delta_i128)
                    .ok_or(LedgerError::ArithmeticOverflow)?;
                let _ = i64::try_from(new_posted).map_err(|_| LedgerError::ArithmeticOverflow)?;
                if *delta_i128 < 0 && !state.allow_negative && new_posted < 0 {
                    let refund_exempt = draft.event_type == JournalEventType::Refund
                        && is_refund_negative_exempt(&state.code);
                    if refund_exempt {
                        tracing::debug!(
                            account_code = %state.code,
                            current_minor = state.posted_minor,
                            delta_minor = delta_i64,
                            "allowing temporary negative balance on refund receivable/payable"
                        );
                    } else {
                        return Err(LedgerError::InsufficientBalance {
                            account_id: LedgerAccountId::from_uuid(*acct_uuid),
                            account_code: state.code.clone(),
                            current_minor: state.posted_minor,
                            delta_minor: delta_i64,
                        });
                    }
                }
            }
            JournalStatus::Voided => {}
        }

        if delta_i64 != 0 {
            balance_updates.push((*acct_uuid, delta_i64));
        }
    }

    // Insert journal idempotently (handles concurrent races after lock acquisition).
    let journal_uuid = draft.id.into_uuid();
    let payment_intent_uuid = draft.payment_intent_id.map(PaymentIntentId::into_uuid);
    let reverses_uuid = draft.reverses_journal_id.map(LedgerJournalId::into_uuid);
    let event_type_str = draft.event_type.as_str();

    let inserted = sqlx::query!(
        r#"
        INSERT INTO ledger_journals (
            id, idempotency_key, payment_intent_id, reverses_journal_id, event_type, status, description
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (idempotency_key) DO NOTHING
        RETURNING id
        "#,
        journal_uuid,
        &draft.idempotency_key,
        payment_intent_uuid,
        reverses_uuid,
        event_type_str,
        draft.status as JournalStatus,
        &draft.description
    )
    .fetch_optional(&mut **tx)
    .await?;

    let Some(inserted_row) = inserted else {
        let existing = sqlx::query!(
            r#"
            SELECT id
            FROM ledger_journals
            WHERE idempotency_key = $1
            "#,
            &draft.idempotency_key
        )
        .fetch_one(&mut **tx)
        .await?;
        return Ok(LedgerJournalId::from_uuid(existing.id));
    };

    // Append immutable ledger entries.
    for leg in &draft.legs {
        let entry_id = Uuid::now_v7();
        sqlx::query!(
            r#"
            INSERT INTO ledger_entries (
                id, journal_id, account_id, direction, amount_minor, currency
            )
            VALUES ($1, $2, $3, $4, $5, $6)
            "#,
            entry_id,
            inserted_row.id,
            leg.account_id.into_uuid(),
            leg.direction as EntryDirection,
            leg.amount.get(),
            leg.currency.as_str()
        )
        .execute(&mut **tx)
        .await?;
    }

    // Update ledger_balances in ascending account_id order.
    match draft.status {
        JournalStatus::Pending => {
            for (acct_uuid, delta_i64) in balance_updates {
                sqlx::query!(
                    r#"
                    UPDATE ledger_balances
                    SET pending_minor = pending_minor + $2,
                        version       = version + 1,
                        updated_at    = now()
                    WHERE account_id = $1
                    "#,
                    acct_uuid,
                    delta_i64
                )
                .execute(&mut **tx)
                .await?;
            }
        }
        JournalStatus::Posted => {
            for (acct_uuid, delta_i64) in balance_updates {
                sqlx::query!(
                    r#"
                    UPDATE ledger_balances
                    SET posted_minor = posted_minor + $2,
                        version      = version + 1,
                        updated_at   = now()
                    WHERE account_id = $1
                    "#,
                    acct_uuid,
                    delta_i64
                )
                .execute(&mut **tx)
                .await?;
            }
        }
        JournalStatus::Voided => {}
    }

    Ok(LedgerJournalId::from_uuid(inserted_row.id))
}

/// Atomically validates, pre-locks ALL participating accounts across multiple journals in ascending
/// `account_id` order, and posts every [`JournalDraft`] within the same PostgreSQL transaction.
///
/// Using [`post_journals`] whenever a single transaction emits multiple journals (for example
/// `AUTH_HOLD` + `AUTH_RELEASE` + `CAPTURE` during auto-capture) guarantees every row lock is
/// acquired upfront in one sorted union, eliminating two-phase lock-escalation AB-BA deadlocks.
pub async fn post_journals(
    tx: &mut Transaction<'_, Postgres>,
    drafts: Vec<JournalDraft>,
) -> Result<Vec<LedgerJournalId>, LedgerError> {
    if drafts.is_empty() {
        return Ok(Vec::new());
    }

    for draft in &drafts {
        validate_journal_draft(draft)?;
    }

    if drafts.len() > 1 {
        let mut union_account_ids: Vec<Uuid> = drafts
            .iter()
            .flat_map(|draft| draft.legs.iter().map(|leg| leg.account_id.into_uuid()))
            .collect();
        union_account_ids.sort_unstable();
        union_account_ids.dedup();

        if !union_account_ids.is_empty() {
            let _locked_ids: Vec<Uuid> = sqlx::query_scalar!(
                r#"
                SELECT account_id
                FROM ledger_balances
                WHERE account_id = ANY($1)
                ORDER BY account_id ASC
                FOR UPDATE
                "#,
                &union_account_ids
            )
            .fetch_all(&mut **tx)
            .await?;
        }
    }

    let mut posted_ids = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let journal_id = post_journal(tx, draft).await?;
        posted_ids.push(journal_id);
    }
    Ok(posted_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc02_unit_unbalanced_and_too_few_legs_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let acct_a = LedgerAccountId::new();
        let acct_b = LedgerAccountId::new();

        let unbalanced = JournalDraft {
            id: LedgerJournalId::new(),
            idempotency_key: "unit-unbalanced".to_owned(),
            payment_intent_id: None,
            reverses_journal_id: None,
            event_type: JournalEventType::Capture,
            status: JournalStatus::Posted,
            description: "Unbalanced test".to_owned(),
            legs: vec![
                EntryLeg {
                    account_id: acct_a,
                    direction: EntryDirection::Debit,
                    amount: PositiveMinorUnits::new(500)?,
                    currency: Currency::USD,
                },
                EntryLeg {
                    account_id: acct_b,
                    direction: EntryDirection::Credit,
                    amount: PositiveMinorUnits::new(400)?,
                    currency: Currency::USD,
                },
            ],
        };

        assert!(matches!(
            validate_journal_draft(&unbalanced),
            Err(LedgerError::UnbalancedJournal {
                currency: Currency::USD,
                debit_sum: 500,
                credit_sum: 400,
            })
        ));

        let single_leg = JournalDraft {
            id: LedgerJournalId::new(),
            idempotency_key: "unit-one-leg".to_owned(),
            payment_intent_id: None,
            reverses_journal_id: None,
            event_type: JournalEventType::Capture,
            status: JournalStatus::Posted,
            description: "Single leg test".to_owned(),
            legs: vec![EntryLeg {
                account_id: acct_a,
                direction: EntryDirection::Debit,
                amount: PositiveMinorUnits::new(500)?,
                currency: Currency::USD,
            }],
        };

        assert!(matches!(
            validate_journal_draft(&single_leg),
            Err(LedgerError::TooFewLegs { count: 1 })
        ));

        Ok(())
    }
}
