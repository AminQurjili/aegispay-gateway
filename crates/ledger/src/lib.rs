//! Double-entry ledger posting engine, lock-ordered balance updater, and reporting queries.
//!
//! This crate is the sole component authorized to post [`JournalDraft`] entries and mutate
//! `ledger_balances` in PostgreSQL.

pub mod accounts;
pub mod error;
pub mod posting;
pub mod queries;
pub mod templates;

pub use accounts::{
    MerchantLedgerAccounts, SHARD_BUCKETS, SystemLedgerAccounts, ensure_merchant_accounts,
    ensure_suspense_account, resolve_system_accounts, select_bucket,
};
pub use error::LedgerError;
pub use posting::{
    AccountType, EntryDirection, EntryLeg, JournalDraft, JournalEventType, JournalStatus,
    post_journal, post_journals, validate_journal_draft,
};
pub use queries::{
    AccountGroupBalance, CurrencyTrialBalance, JournalFilter, LedgerEntryDetail,
    LedgerJournalSummary, LedgerJournalWithEntries, MerchantCurrencyBalance,
    MerchantLedgerEntryRow, get_journal_with_entries, get_merchant_balances,
    list_account_group_balances, list_journals, list_merchant_entries, verify_global_trial_balance,
};
pub use templates::{
    CaptureAmounts, JournalContext, build_auth_hold_journal, build_auth_release_journal,
    build_auth_void_journal, build_capture_journal, build_refund_journal,
};

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "ledger"
}
