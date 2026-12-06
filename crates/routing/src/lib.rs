//! PoP router, Valkey circuit breakers, and 2-phase `PaymentService` orchestrator.

pub mod circuit_breaker;
pub mod error;
pub mod router;
pub mod service;

pub use circuit_breaker::{
    CircuitBreakerConfig, CircuitBreakerRegistry, CircuitBreakerStatus, CircuitState,
    DEFAULT_FAILURE_THRESHOLD, DEFAULT_FAILURE_WINDOW, DEFAULT_OPEN_DURATION,
};
pub use error::PaymentServiceError;
pub use router::{PoPRouter, PopRegistry, SelectedPop, StripeConnectorConfig};
pub use service::{
    CaptureIntentInput, Complete3dsInput, ConfirmIntentInput, ConfirmIntentResult,
    CreateIntentInput, CreateRefundInput, CreatedIntentResult, PaymentService, RefundResult,
    VoidIntentInput,
};

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "routing"
}
