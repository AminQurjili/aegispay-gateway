//! Typed error definitions for the AegisPay routing engine and `PaymentService`.

use thiserror::Error;
use time::OffsetDateTime;

use domain::connector::{CanonicalDeclineCode, ConnectorError};
use domain::ids::{IdError, MerchantId, PaymentIntentId};
use domain::intent::{IntentError, PaymentIntentStatus};
use domain::money::{Currency, MoneyError, NonNegativeMinorUnits, PositiveMinorUnits};
use ledger::LedgerError;
use storage::StorageError;
use storage::merchants::MerchantStatus;

/// Errors returned by [`crate::PoPRouter`], [`crate::CircuitBreakerRegistry`], and [`crate::PaymentService`].
#[derive(Debug, Error)]
pub enum PaymentServiceError {
    /// Target merchant tenant does not exist.
    #[error("merchant {0} not found")]
    MerchantNotFound(MerchantId),

    /// Target merchant tenant is suspended and blocked from payment processing.
    #[error("merchant {0} is suspended")]
    MerchantSuspended(MerchantId),

    /// Target merchant tenant is not in `ACTIVE` status.
    #[error("merchant {merchant_id} is not active (status: {status:?})")]
    MerchantNotActive {
        /// Target merchant ID.
        merchant_id: MerchantId,
        /// Current merchant status.
        status: MerchantStatus,
    },

    /// Target payment intent does not exist or is not accessible to the caller's merchant.
    #[error("payment intent {0} not found")]
    IntentNotFound(PaymentIntentId),

    /// Payment intent expired before confirmation could proceed.
    #[error("payment intent {intent_id} expired at {expires_at}")]
    IntentExpired {
        /// Target payment intent ID.
        intent_id: PaymentIntentId,
        /// Expiration timestamp.
        expires_at: OffsetDateTime,
    },

    /// Payment intent is not in a valid lifecycle state for the requested operation.
    #[error("payment intent {intent_id} is in status {current_status}, expected {expected}")]
    InvalidIntentState {
        /// Target payment intent ID.
        intent_id: PaymentIntentId,
        /// Current persisted status.
        current_status: PaymentIntentStatus,
        /// Expected status(es).
        expected: &'static str,
    },

    /// Provided `client_secret` did not match the intent's stored SHA-256 hash.
    #[error("invalid payment intent client_secret")]
    InvalidClientSecret,

    /// Card summary was required for confirmation but missing.
    #[error("card summary is required to confirm a CREATED payment intent")]
    MissingCardSummary,

    /// No enabled PoP connector with an open circuit permit is available for the requested currency.
    #[error("no healthy PoP connector available for currency {currency}")]
    NoHealthyPopAvailable {
        /// Payment currency.
        currency: Currency,
    },

    /// Referenced PoP connector is not registered in `PopRegistry`.
    #[error("PoP connector '{provider_id}' unavailable: {reason}")]
    ConnectorUnavailable {
        /// Target provider ID.
        provider_id: String,
        /// Diagnostic reason.
        reason: String,
    },

    /// Upstream processor reference was missing from the winning authorization/capture attempt.
    #[error("missing upstream pop_reference for payment intent {0}")]
    MissingPopReference(PaymentIntentId),

    /// Requested capture exceeds remaining capturable authorized amount.
    #[error(
        "capture amount {requested} exceeds remaining capturable {remaining_capturable} (authorized {authorized})"
    )]
    CaptureExceedsAuthorized {
        /// Amount requested to capture.
        requested: PositiveMinorUnits,
        /// Remaining uncaptured minor units.
        remaining_capturable: NonNegativeMinorUnits,
        /// Original authorized amount.
        authorized: PositiveMinorUnits,
    },

    /// Requested refund exceeds captured minus already-refunded amount.
    #[error(
        "refund amount {requested} plus already refunded {already_refunded} exceeds captured amount {captured}"
    )]
    RefundExceedsCapturedAmount {
        /// Amount requested to refund.
        requested: PositiveMinorUnits,
        /// Cumulative already-refunded minor units.
        already_refunded: NonNegativeMinorUnits,
        /// Cumulative captured minor units.
        captured: NonNegativeMinorUnits,
    },

    /// Upstream processor declined a capture, void, or refund request.
    #[error("upstream processor declined operation ({code}): {message}")]
    UpstreamDeclined {
        /// Canonical decline code.
        code: CanonicalDeclineCode,
        /// Sanitized decline message.
        message: String,
    },

    /// Upstream processor call timed out ambiguously (used for refund/capture ambiguity).
    #[error("upstream processor call timed out ambiguously: {reason}")]
    TimeoutAmbiguous {
        /// Sanitized diagnostic reason.
        reason: String,
    },

    /// Optimistic concurrency conflict while updating a payment intent.
    #[error("payment intent was modified concurrently; please retry")]
    ConcurrencyConflict,

    /// Invalid configuration or input parameters.
    #[error("invalid routing or service configuration: {0}")]
    Configuration(String),

    /// Cryptographic or random number generator failure.
    #[error("cryptographic failure: {0}")]
    Crypto(String),

    /// Upstream connector boundary failure.
    #[error(transparent)]
    Connector(#[from] ConnectorError),

    /// Domain typestate or validation error.
    #[error(transparent)]
    Domain(IntentError),

    /// Monetary arithmetic or currency validation error.
    #[error(transparent)]
    Money(#[from] MoneyError),

    /// Identifier parsing or validation error.
    #[error(transparent)]
    Id(#[from] IdError),

    /// Double-entry ledger posting failure.
    #[error(transparent)]
    Ledger(#[from] LedgerError),

    /// Underlying PostgreSQL repository error.
    #[error(transparent)]
    Storage(StorageError),

    /// Underlying SQLx error.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<IntentError> for PaymentServiceError {
    fn from(err: IntentError) -> Self {
        match err {
            IntentError::CaptureExceedsAuthorized {
                requested,
                remaining_capturable,
                authorized,
            } => Self::CaptureExceedsAuthorized {
                requested,
                remaining_capturable,
                authorized,
            },
            IntentError::RefundExceedsCapturedAmount {
                requested,
                already_refunded,
                captured,
            } => Self::RefundExceedsCapturedAmount {
                requested,
                already_refunded,
                captured,
            },
            other => Self::Domain(other),
        }
    }
}

impl From<StorageError> for PaymentServiceError {
    fn from(err: StorageError) -> Self {
        match err {
            StorageError::ConcurrencyConflict => Self::ConcurrencyConflict,
            other => Self::Storage(other),
        }
    }
}
