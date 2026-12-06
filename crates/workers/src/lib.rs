//! Background workers: HMAC-SHA256 webhook dispatcher, timeout reconciliation, and ledger integrity monitor.

use thiserror::Error;

pub mod ledger_monitor;
pub mod reconciler;
pub mod webhooks;

pub use ledger_monitor::run_ledger_integrity_check;
pub use reconciler::run_reconciler_tick;
pub use webhooks::{
    DEFAULT_MAX_SIGNATURE_SKEW_SECS, build_webhook_http_client, run_webhook_tick,
    sign_webhook_payload, validate_webhook_target_url, verify_webhook_signature,
};

/// Errors produced by background worker ticks, SSRF guards, or configuration.
#[derive(Debug, Error)]
pub enum WorkerError {
    /// Database repository failure.
    #[error("storage error: {0}")]
    Storage(#[from] storage::StorageError),

    /// Double-entry ledger query or posting failure.
    #[error("ledger error: {0}")]
    Ledger(#[from] ledger::LedgerError),

    /// Payment orchestration or reconciliation resolution failure.
    #[error("payment service error: {0}")]
    PaymentService(#[from] routing::PaymentServiceError),

    /// Domain typestate or validation failure.
    #[error("domain error: {0}")]
    Domain(#[from] domain::intent::IntentError),

    /// Monetary arithmetic or minor-unit validation failure.
    #[error("money error: {0}")]
    Money(#[from] domain::money::MoneyError),

    /// Upstream processor connector failure.
    #[error("connector error: {0}")]
    Connector(#[from] domain::connector::ConnectorError),

    /// Malformed or non-HTTP(S) webhook URL.
    #[error("invalid webhook URL: {0}")]
    InvalidWebhookUrl(String),

    /// Outbound webhook target rejected by SSRF guard.
    #[error("webhook target blocked by SSRF guard: {0}")]
    SsrfBlocked(String),

    /// HMAC signing or cryptographic failure.
    #[error("cryptographic error: {0}")]
    Crypto(String),

    /// JSON serialization failure.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// HTTP client construction or transport failure.
    #[error("http client error: {0}")]
    Http(#[from] reqwest::Error),

    /// Worker startup or environment configuration error.
    #[error("configuration error: {0}")]
    Config(String),
}

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "workers"
}
