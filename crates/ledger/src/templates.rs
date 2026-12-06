//! Canonical financial journal templates for authorization, void, release, capture, and refund.

use domain::ids::{LedgerAccountId, LedgerJournalId, PaymentIntentId};
use domain::money::{Currency, NonNegativeMinorUnits, PositiveMinorUnits};

use crate::accounts::{MerchantLedgerAccounts, SystemLedgerAccounts};
use crate::error::LedgerError;
use crate::posting::{EntryDirection, EntryLeg, JournalDraft, JournalEventType, JournalStatus};

/// Common metadata shared across all canonical journal templates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalContext {
    /// Deterministic or newly generated journal identifier.
    pub journal_id: LedgerJournalId,
    /// Caller-supplied idempotency key (`ledger_journals.idempotency_key`).
    pub idempotency_key: String,
    /// Associated payment intent identifier.
    pub payment_intent_id: PaymentIntentId,
    /// ISO 4217 currency of all legs in the journal.
    pub currency: Currency,
    /// Human-readable audit description.
    pub description: String,
}

/// Monetary breakdown for a settlement capture journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureAmounts {
    /// Gross captured amount.
    pub gross: PositiveMinorUnits,
    /// Gateway fee retained from merchant payout.
    pub fee: NonNegativeMinorUnits,
    /// Upstream PoP processing cost expense.
    pub pop_cost: NonNegativeMinorUnits,
}

/// Builds a `PENDING` authorization memo hold (`AUTH_HOLD`) journal:
/// - `DEBIT` `ACQ:{pop}:RECEIVABLE:{ccy}:{bucket}` for `amount`
/// - `CREDIT` `MERCH:{id}:PENDING:{ccy}` for `amount`
#[must_use]
pub fn build_auth_hold_journal(
    ctx: JournalContext,
    amount: PositiveMinorUnits,
    merchant_accounts: MerchantLedgerAccounts,
    system_accounts: SystemLedgerAccounts,
) -> JournalDraft {
    JournalDraft {
        id: ctx.journal_id,
        idempotency_key: ctx.idempotency_key,
        payment_intent_id: Some(ctx.payment_intent_id),
        reverses_journal_id: None,
        event_type: JournalEventType::AuthHold,
        status: JournalStatus::Pending,
        description: ctx.description,
        legs: vec![
            EntryLeg {
                account_id: system_accounts.acq_receivable_id,
                direction: EntryDirection::Debit,
                amount,
                currency: ctx.currency,
            },
            EntryLeg {
                account_id: merchant_accounts.pending_account_id,
                direction: EntryDirection::Credit,
                amount,
                currency: ctx.currency,
            },
        ],
    }
}

/// Builds a `PENDING` authorization void reversal (`AUTH_VOID`) journal:
/// - `DEBIT` `MERCH:{id}:PENDING:{ccy}` for `amount`
/// - `CREDIT` `ACQ:{pop}:RECEIVABLE:{ccy}:{bucket}` for `amount`
///
/// `acq_receivable_id` MUST be the same sharded receivable account debited by `reverses_journal_id`.
#[must_use]
pub fn build_auth_void_journal(
    ctx: JournalContext,
    reverses_journal_id: LedgerJournalId,
    amount: PositiveMinorUnits,
    merchant_accounts: MerchantLedgerAccounts,
    acq_receivable_id: LedgerAccountId,
) -> JournalDraft {
    JournalDraft {
        id: ctx.journal_id,
        idempotency_key: ctx.idempotency_key,
        payment_intent_id: Some(ctx.payment_intent_id),
        reverses_journal_id: Some(reverses_journal_id),
        event_type: JournalEventType::AuthVoid,
        status: JournalStatus::Pending,
        description: ctx.description,
        legs: vec![
            EntryLeg {
                account_id: merchant_accounts.pending_account_id,
                direction: EntryDirection::Debit,
                amount,
                currency: ctx.currency,
            },
            EntryLeg {
                account_id: acq_receivable_id,
                direction: EntryDirection::Credit,
                amount,
                currency: ctx.currency,
            },
        ],
    }
}

/// Builds a `PENDING` authorization hold release (`AUTH_RELEASE`) journal posted alongside capture:
/// - `DEBIT` `MERCH:{id}:PENDING:{ccy}` for `amount`
/// - `CREDIT` `ACQ:{pop}:RECEIVABLE:{ccy}:{bucket}` for `amount`
///
/// `acq_receivable_id` MUST be the same sharded receivable account debited by `reverses_journal_id`.
#[must_use]
pub fn build_auth_release_journal(
    ctx: JournalContext,
    reverses_journal_id: LedgerJournalId,
    amount: PositiveMinorUnits,
    merchant_accounts: MerchantLedgerAccounts,
    acq_receivable_id: LedgerAccountId,
) -> JournalDraft {
    JournalDraft {
        id: ctx.journal_id,
        idempotency_key: ctx.idempotency_key,
        payment_intent_id: Some(ctx.payment_intent_id),
        reverses_journal_id: Some(reverses_journal_id),
        event_type: JournalEventType::AuthRelease,
        status: JournalStatus::Pending,
        description: ctx.description,
        legs: vec![
            EntryLeg {
                account_id: merchant_accounts.pending_account_id,
                direction: EntryDirection::Debit,
                amount,
                currency: ctx.currency,
            },
            EntryLeg {
                account_id: acq_receivable_id,
                direction: EntryDirection::Credit,
                amount,
                currency: ctx.currency,
            },
        ],
    }
}

/// Builds a `POSTED` settlement capture (`CAPTURE`) journal:
/// - `DEBIT` `ACQ:{pop}:RECEIVABLE:{ccy}:{bucket}` `gross`
/// - `CREDIT` `MERCH:{id}:PAYABLE:{ccy}` `gross - fee` (omitted only if `gross == fee`)
/// - `CREDIT` `SYS:FEE_REVENUE:{ccy}:{bucket}` `fee` (omitted if `fee == 0`)
/// - `DEBIT` `SYS:POP_COST:{ccy}:{bucket}` `pop_cost` (omitted if `pop_cost == 0`)
/// - `CREDIT` `ACQ:{pop}:RECEIVABLE:{ccy}:{bucket}` `pop_cost` (omitted if `pop_cost == 0`)
///
/// Zero-amount legs are omitted because `ledger_entries.amount_minor > 0` is enforced in PostgreSQL.
pub fn build_capture_journal(
    ctx: JournalContext,
    amounts: CaptureAmounts,
    merchant_accounts: MerchantLedgerAccounts,
    system_accounts: SystemLedgerAccounts,
) -> Result<JournalDraft, LedgerError> {
    let net_merchant_i64 = amounts
        .gross
        .get()
        .checked_sub(amounts.fee.get())
        .ok_or(LedgerError::ArithmeticOverflow)?;
    if net_merchant_i64 < 0 {
        return Err(LedgerError::InvalidInput(format!(
            "merchant fee ({}) exceeds gross capture amount ({})",
            amounts.fee.get(),
            amounts.gross.get()
        )));
    }

    let mut legs = Vec::with_capacity(5);
    legs.push(EntryLeg {
        account_id: system_accounts.acq_receivable_id,
        direction: EntryDirection::Debit,
        amount: amounts.gross,
        currency: ctx.currency,
    });

    if let Ok(net_merchant) = PositiveMinorUnits::new(net_merchant_i64) {
        legs.push(EntryLeg {
            account_id: merchant_accounts.payable_account_id,
            direction: EntryDirection::Credit,
            amount: net_merchant,
            currency: ctx.currency,
        });
    }

    if let Ok(fee_pos) = amounts.fee.into_positive() {
        legs.push(EntryLeg {
            account_id: system_accounts.fee_revenue_id,
            direction: EntryDirection::Credit,
            amount: fee_pos,
            currency: ctx.currency,
        });
    }

    if let Ok(pop_cost_pos) = amounts.pop_cost.into_positive() {
        legs.push(EntryLeg {
            account_id: system_accounts.pop_cost_id,
            direction: EntryDirection::Debit,
            amount: pop_cost_pos,
            currency: ctx.currency,
        });
        legs.push(EntryLeg {
            account_id: system_accounts.acq_receivable_id,
            direction: EntryDirection::Credit,
            amount: pop_cost_pos,
            currency: ctx.currency,
        });
    }

    Ok(JournalDraft {
        id: ctx.journal_id,
        idempotency_key: ctx.idempotency_key,
        payment_intent_id: Some(ctx.payment_intent_id),
        reverses_journal_id: None,
        event_type: JournalEventType::Capture,
        status: JournalStatus::Posted,
        description: ctx.description,
        legs,
    })
}

/// Builds a `POSTED` full or partial refund (`REFUND`) journal:
/// - `DEBIT` `MERCH:{id}:PAYABLE:{ccy}` for `refund_amount`
/// - `CREDIT` `ACQ:{pop}:RECEIVABLE:{ccy}:{bucket}` for `refund_amount`
#[must_use]
pub fn build_refund_journal(
    ctx: JournalContext,
    refund_amount: PositiveMinorUnits,
    merchant_accounts: MerchantLedgerAccounts,
    acq_receivable_id: LedgerAccountId,
) -> JournalDraft {
    JournalDraft {
        id: ctx.journal_id,
        idempotency_key: ctx.idempotency_key,
        payment_intent_id: Some(ctx.payment_intent_id),
        reverses_journal_id: None,
        event_type: JournalEventType::Refund,
        status: JournalStatus::Posted,
        description: ctx.description,
        legs: vec![
            EntryLeg {
                account_id: merchant_accounts.payable_account_id,
                direction: EntryDirection::Debit,
                amount: refund_amount,
                currency: ctx.currency,
            },
            EntryLeg {
                account_id: acq_receivable_id,
                direction: EntryDirection::Credit,
                amount: refund_amount,
                currency: ctx.currency,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::posting::validate_journal_draft;

    fn sample_accounts() -> (MerchantLedgerAccounts, SystemLedgerAccounts) {
        (
            MerchantLedgerAccounts {
                pending_account_id: LedgerAccountId::new(),
                payable_account_id: LedgerAccountId::new(),
            },
            SystemLedgerAccounts {
                acq_receivable_id: LedgerAccountId::new(),
                fee_revenue_id: LedgerAccountId::new(),
                pop_cost_id: LedgerAccountId::new(),
            },
        )
    }

    #[test]
    fn capture_template_omits_zero_legs_and_balances() -> Result<(), Box<dyn std::error::Error>> {
        let (merch, sys) = sample_accounts();

        let draft = build_capture_journal(
            JournalContext {
                journal_id: LedgerJournalId::new(),
                idempotency_key: "cap-zero-fees".to_owned(),
                payment_intent_id: PaymentIntentId::new(),
                currency: Currency::USD,
                description: "Zero fee capture".to_owned(),
            },
            CaptureAmounts {
                gross: PositiveMinorUnits::new(10_000)?,
                fee: NonNegativeMinorUnits::ZERO,
                pop_cost: NonNegativeMinorUnits::ZERO,
            },
            merch,
            sys,
        )?;
        assert_eq!(draft.legs.len(), 2);
        validate_journal_draft(&draft)?;

        let fee_exceeds = build_capture_journal(
            JournalContext {
                journal_id: LedgerJournalId::new(),
                idempotency_key: "cap-bad-fee".to_owned(),
                payment_intent_id: PaymentIntentId::new(),
                currency: Currency::USD,
                description: "Invalid fee".to_owned(),
            },
            CaptureAmounts {
                gross: PositiveMinorUnits::new(100)?,
                fee: NonNegativeMinorUnits::new(101)?,
                pop_cost: NonNegativeMinorUnits::ZERO,
            },
            merch,
            sys,
        );
        assert!(matches!(fee_exceeds, Err(LedgerError::InvalidInput(_))));

        Ok(())
    }
}
