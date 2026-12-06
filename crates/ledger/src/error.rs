//! Error types for the AegisPay double-entry ledger engine.

use domain::ids::LedgerAccountId;
use domain::money::{Currency, MoneyError};
use thiserror::Error;

/// Errors returned by ledger validation, posting, and query operations.
#[derive(Debug, Error)]
pub enum LedgerError {
    /// A journal draft contained fewer than two entry legs.
    #[error("ledger journal must contain at least 2 legs, got {count}")]
    TooFewLegs {
        /// Number of legs supplied in the draft.
        count: usize,
    },

    /// A journal draft did not balance to zero for a given currency.
    #[error(
        "unbalanced ledger journal for {currency}: debits ({debit_sum}) != credits ({credit_sum})"
    )]
    UnbalancedJournal {
        /// ISO 4217 currency with the imbalance.
        currency: Currency,
        /// Sum of DEBIT legs in minor units.
        debit_sum: i128,
        /// Sum of CREDIT legs in minor units.
        credit_sum: i128,
    },

    /// A referenced ledger account does not exist.
    #[error("ledger account {account_id} not found")]
    AccountNotFound {
        /// Missing ledger account identifier.
        account_id: LedgerAccountId,
    },

    /// A leg currency did not match the target ledger account currency.
    #[error(
        "currency mismatch on account {account_id}: account is {account_currency}, leg is {leg_currency}"
    )]
    CurrencyMismatch {
        /// Target ledger account identifier.
        account_id: LedgerAccountId,
        /// Currency configured on the ledger account.
        account_currency: Currency,
        /// Currency supplied on the entry leg.
        leg_currency: Currency,
    },

    /// Posting would push a non-negative account balance below zero.
    #[error(
        "insufficient balance on account {account_code} ({account_id}): current={current_minor}, delta={delta_minor}"
    )]
    InsufficientBalance {
        /// Target ledger account identifier.
        account_id: LedgerAccountId,
        /// Canonical account code.
        account_code: String,
        /// Current balance before the posting.
        current_minor: i64,
        /// Requested signed delta in minor units.
        delta_minor: i64,
    },

    /// Invalid input supplied to a ledger template or account resolver.
    #[error("invalid ledger input: {0}")]
    InvalidInput(String),

    /// Integer arithmetic overflow or underflow during balance computation.
    #[error("ledger arithmetic overflow")]
    ArithmeticOverflow,

    /// Monetary validation error from the domain crate.
    #[error(transparent)]
    Money(#[from] MoneyError),

    /// Unexpected enum or currency representation stored in PostgreSQL.
    #[error("invalid persisted ledger value: {0}")]
    InvalidPersistedValue(String),

    /// Underlying SQLx PostgreSQL error.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}
