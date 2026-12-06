//! Upstream Point-of-Presence (PoP) and Phase 4 acquirer connector contracts.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ids::{MerchantId, PaymentAttemptId, PaymentIntentId, RefundId};
use crate::intent::{CaptureMethod, CardSummary};
use crate::money::{PositiveMinorUnits, PositiveMoney};

/// Boxed `Send` future alias used by the object-safe [`ProcessorConnector`] trait.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Canonical, processor-agnostic decline taxonomy shared across all PoP connectors and Phase 4 ISO 8583.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CanonicalDeclineCode {
    /// Cardholder account has insufficient available balance.
    InsufficientFunds,
    /// Issuing bank declined without specifying a finer reason.
    DoNotHonor,
    /// Card expiration date has passed.
    ExpiredCard,
    /// Security code (CVV/CVC) verification failed.
    IncorrectCvc,
    /// Declined by issuer or processor fraud/risk controls.
    SuspectedFraud,
    /// Issuer host or network temporarily unreachable (eligible for failover).
    IssuerUnavailable,
    /// Transient processor or gateway error (eligible for failover).
    ProcessingError,
    /// Card type, scheme, or currency is not supported.
    CardNotSupported,
    /// Requested amount violated scheme or processor bounds.
    InvalidAmount,
    /// Card or account exceeded velocity limits.
    VelocityLimitExceeded,
    /// Issuer requires 3DS / Strong Customer Authentication.
    AuthenticationRequired,
    /// Unmapped processor decline code.
    Unknown,
}

impl CanonicalDeclineCode {
    /// Returns the canonical `SCREAMING_SNAKE_CASE` identifier.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::InsufficientFunds => "INSUFFICIENT_FUNDS",
            Self::DoNotHonor => "DO_NOT_HONOR",
            Self::ExpiredCard => "EXPIRED_CARD",
            Self::IncorrectCvc => "INCORRECT_CVC",
            Self::SuspectedFraud => "SUSPECTED_FRAUD",
            Self::IssuerUnavailable => "ISSUER_UNAVAILABLE",
            Self::ProcessingError => "PROCESSING_ERROR",
            Self::CardNotSupported => "CARD_NOT_SUPPORTED",
            Self::InvalidAmount => "INVALID_AMOUNT",
            Self::VelocityLimitExceeded => "VELOCITY_LIMIT_EXCEEDED",
            Self::AuthenticationRequired => "AUTHENTICATION_REQUIRED",
            Self::Unknown => "UNKNOWN",
        }
    }

    /// Returns `true` if this decline represents a transient upstream condition eligible for PoP failover.
    #[must_use]
    pub const fn is_retryable_on_other_pop(&self) -> bool {
        matches!(self, Self::IssuerUnavailable | Self::ProcessingError)
    }
}

impl fmt::Display for CanonicalDeclineCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown decline code string.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown canonical decline code: {0}")]
pub struct ParseDeclineCodeError(pub String);

impl FromStr for CanonicalDeclineCode {
    type Err = ParseDeclineCodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "INSUFFICIENT_FUNDS" => Ok(Self::InsufficientFunds),
            "DO_NOT_HONOR" => Ok(Self::DoNotHonor),
            "EXPIRED_CARD" => Ok(Self::ExpiredCard),
            "INCORRECT_CVC" => Ok(Self::IncorrectCvc),
            "SUSPECTED_FRAUD" => Ok(Self::SuspectedFraud),
            "ISSUER_UNAVAILABLE" => Ok(Self::IssuerUnavailable),
            "PROCESSING_ERROR" => Ok(Self::ProcessingError),
            "CARD_NOT_SUPPORTED" => Ok(Self::CardNotSupported),
            "INVALID_AMOUNT" => Ok(Self::InvalidAmount),
            "VELOCITY_LIMIT_EXCEEDED" => Ok(Self::VelocityLimitExceeded),
            "AUTHENTICATION_REQUIRED" => Ok(Self::AuthenticationRequired),
            "UNKNOWN" => Ok(Self::Unknown),
            _ => Err(ParseDeclineCodeError(s.to_owned())),
        }
    }
}

/// Errors produced at the connector boundary (not to be confused with card declines).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConnectorError {
    /// Transport or DNS/TLS failure before receiving a valid response.
    #[error("connector transport error: {0}")]
    Transport(String),
    /// Upstream request exceeded its strict timeout budget.
    #[error("connector request timed out")]
    Timeout,
    /// Upstream returned malformed JSON or violated the connector contract.
    #[error("invalid upstream response: {0}")]
    InvalidResponse(String),
    /// Connector failed to interact with the isolated PCI vault proxy.
    #[error("vault proxy error: {0}")]
    VaultProxy(String),
    /// Connector does not support the requested operation.
    #[error("unsupported connector operation: {0}")]
    UnsupportedOperation(String),
    /// Invalid connector configuration.
    #[error("connector configuration error: {0}")]
    Configuration(String),
}

/// Authorization request sent from the routing/orchestration layer to a [`ProcessorConnector`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthRequest {
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Attempt ID used as the upstream idempotency reference.
    pub attempt_id: PaymentAttemptId,
    /// Tenant merchant ID.
    pub merchant_id: MerchantId,
    /// Strictly positive monetary amount and currency.
    pub amount: PositiveMoney,
    /// Whether the PoP should authorize-only or auto-capture.
    pub capture_method: CaptureMethod,
    /// Non-sensitive card metadata + opaque vault token (never raw PAN/CVV).
    pub card: CardSummary,
    /// Explicit idempotency key forwarded upstream.
    pub idempotency_key: String,
    /// Optional customer email for risk/receipt context.
    pub customer_email: Option<String>,
    /// Optional 3DS2 OTP/authentication payload when resuming a challenge.
    pub three_ds_otp: Option<String>,
}

/// Capture request against an existing upstream authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRequest {
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Attempt ID for this capture attempt.
    pub attempt_id: PaymentAttemptId,
    /// Upstream processor transaction reference returned during authorization.
    pub pop_reference: String,
    /// Amount to capture (full or partial).
    pub amount: PositiveMoney,
    /// Explicit idempotency key forwarded upstream.
    pub idempotency_key: String,
}

/// Void/cancel request against an uncaptured upstream authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoidRequest {
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Attempt ID for this void operation.
    pub attempt_id: PaymentAttemptId,
    /// Upstream processor transaction reference returned during authorization.
    pub pop_reference: String,
    /// Explicit idempotency key forwarded upstream.
    pub idempotency_key: String,
}

/// Refund request against a previously captured payment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefundRequest {
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Domain refund ID.
    pub refund_id: RefundId,
    /// Upstream processor transaction reference of the captured payment.
    pub pop_reference: String,
    /// Refund amount (full or partial).
    pub amount: PositiveMoney,
    /// Optional merchant-supplied refund reason.
    pub reason: Option<String>,
    /// Explicit idempotency key forwarded upstream.
    pub idempotency_key: String,
}

/// Inquiry request sent by the reconciliation worker to resolve `UnknownPendingRecon` attempts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InquiryRequest {
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Original attempt ID sent to the upstream processor.
    pub attempt_id: PaymentAttemptId,
    /// Optional upstream processor reference if one was recorded.
    pub pop_reference: Option<String>,
}

/// Canonical outcome returned by [`ProcessorConnector`] operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectorOutcome {
    /// Funds authorized (hold placed); capture must follow.
    Authorized {
        /// Upstream processor reference ID.
        pop_reference: String,
        /// Optional issuer authorization code.
        auth_code: Option<String>,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Funds captured (either via automatic capture or explicit capture).
    Captured {
        /// Upstream processor reference ID.
        pop_reference: String,
        /// Optional issuer authorization code.
        auth_code: Option<String>,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Authorization voided cleanly.
    Voided {
        /// Upstream processor reference ID.
        pop_reference: String,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Refund accepted by the upstream processor.
    Refunded {
        /// Upstream refund reference ID.
        pop_reference: String,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Cardholder must complete a 3DS2 challenge before authorization can finalize.
    Requires3ds {
        /// Upstream processor reference ID.
        pop_reference: String,
        /// Challenge URL or ACS endpoint for the Hosted Checkout modal.
        challenge_url: String,
        /// Optional encoded PaReq / CReq payload.
        pareq: Option<String>,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Soft decline; eligible for cascading failover to a secondary PoP when `retryable_on_other_pop` is true.
    SoftDeclined {
        /// Canonical decline reason.
        code: CanonicalDeclineCode,
        /// Raw provider-specific decline code.
        raw_code: String,
        /// Human-readable message (never contains raw PAN/CVV).
        message: String,
        /// Whether routing may retry this request on another PoP.
        retryable_on_other_pop: bool,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Hard decline; terminal failure (must NOT failover to another PoP).
    HardDeclined {
        /// Canonical decline reason.
        code: CanonicalDeclineCode,
        /// Raw provider-specific decline code.
        raw_code: String,
        /// Human-readable message (never contains raw PAN/CVV).
        message: String,
        /// Observed upstream round-trip latency in milliseconds.
        latency_ms: u64,
    },
    /// Ambiguous timeout, transport error, malformed response, or HTTP 5xx.
    ///
    /// Must ALWAYS transition the `PaymentIntent` to `UnknownPendingRecon` — NEVER directly to `Failed`.
    TimeoutAmbiguous {
        /// Diagnostic summary of the ambiguous failure.
        reason: String,
        /// Observed elapsed time before timeout/error in milliseconds.
        latency_ms: u64,
    },
}

/// Authoritative status returned by [`ProcessorConnector::inquiry`] for an ambiguous attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InquiryOutcome {
    /// Upstream confirmed the attempt succeeded as an authorization.
    Authorized {
        /// Upstream processor reference ID.
        pop_reference: String,
        /// Optional issuer authorization code.
        auth_code: Option<String>,
    },
    /// Upstream confirmed the attempt succeeded and captured funds.
    Captured {
        /// Upstream processor reference ID.
        pop_reference: String,
        /// Optional issuer authorization code.
        auth_code: Option<String>,
        /// Captured minor units confirmed by upstream (if reported).
        captured_amount: Option<PositiveMinorUnits>,
    },
    /// Upstream confirmed the authorization was voided.
    Voided {
        /// Upstream processor reference ID.
        pop_reference: String,
    },
    /// Upstream confirmed the attempt never succeeded or was declined.
    Failed {
        /// Canonical decline reason.
        code: CanonicalDeclineCode,
        /// Raw provider-specific decline code.
        raw_code: String,
        /// Human-readable failure message.
        message: String,
    },
    /// Upstream still has not reached a final state; reconciliation must retry later.
    StillPending,
}

/// Object-safe processor abstraction isolating all Phase 1 PoPs and Phase 4 direct ISO 8583 switches.
///
/// Designed for `Arc<dyn ProcessorConnector>` without requiring procedural macro dependencies.
pub trait ProcessorConnector: Send + Sync {
    /// Stable identifier of this PoP/acquirer (e.g., `"pop_sim_primary"`, `"pop_stripe"`).
    fn provider_id(&self) -> &str;

    /// Performs an authorization (or auth+capture when `req.capture_method == CaptureMethod::Automatic`).
    fn authorize<'a>(
        &'a self,
        req: &'a AuthRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>>;

    /// Captures a previously authorized payment.
    fn capture<'a>(
        &'a self,
        req: &'a CaptureRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>>;

    /// Voids an uncaptured authorization.
    fn void<'a>(
        &'a self,
        req: &'a VoidRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>>;

    /// Refunds a captured payment (full or partial).
    fn refund<'a>(
        &'a self,
        req: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>>;

    /// Queries the upstream processor for the true state of an ambiguous attempt.
    fn inquiry<'a>(
        &'a self,
        req: &'a InquiryRequest,
    ) -> BoxFuture<'a, Result<InquiryOutcome, ConnectorError>>;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    struct DummyConnector;

    impl ProcessorConnector for DummyConnector {
        fn provider_id(&self) -> &str {
            "dummy_pop"
        }

        fn authorize<'a>(
            &'a self,
            _req: &'a AuthRequest,
        ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
            Box::pin(async {
                Ok(ConnectorOutcome::TimeoutAmbiguous {
                    reason: "simulated 504".to_owned(),
                    latency_ms: 12_000,
                })
            })
        }

        fn capture<'a>(
            &'a self,
            _req: &'a CaptureRequest,
        ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
            Box::pin(async { Err(ConnectorError::UnsupportedOperation("capture".to_owned())) })
        }

        fn void<'a>(
            &'a self,
            _req: &'a VoidRequest,
        ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
            Box::pin(async { Err(ConnectorError::UnsupportedOperation("void".to_owned())) })
        }

        fn refund<'a>(
            &'a self,
            _req: &'a RefundRequest,
        ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
            Box::pin(async { Err(ConnectorError::UnsupportedOperation("refund".to_owned())) })
        }

        fn inquiry<'a>(
            &'a self,
            _req: &'a InquiryRequest,
        ) -> BoxFuture<'a, Result<InquiryOutcome, ConnectorError>> {
            Box::pin(async { Ok(InquiryOutcome::StillPending) })
        }
    }

    #[test]
    fn processor_connector_is_object_safe_and_decline_codes_roundtrip()
    -> Result<(), Box<dyn std::error::Error>> {
        let connector: Arc<dyn ProcessorConnector> = Arc::new(DummyConnector);
        assert_eq!(connector.provider_id(), "dummy_pop");

        let codes = [
            CanonicalDeclineCode::InsufficientFunds,
            CanonicalDeclineCode::DoNotHonor,
            CanonicalDeclineCode::ExpiredCard,
            CanonicalDeclineCode::IncorrectCvc,
            CanonicalDeclineCode::SuspectedFraud,
            CanonicalDeclineCode::IssuerUnavailable,
            CanonicalDeclineCode::ProcessingError,
            CanonicalDeclineCode::CardNotSupported,
            CanonicalDeclineCode::InvalidAmount,
            CanonicalDeclineCode::VelocityLimitExceeded,
            CanonicalDeclineCode::AuthenticationRequired,
            CanonicalDeclineCode::Unknown,
        ];

        for code in codes {
            let parsed: CanonicalDeclineCode = code.as_str().parse()?;
            assert_eq!(parsed, code);
        }

        assert!(CanonicalDeclineCode::IssuerUnavailable.is_retryable_on_other_pop());
        assert!(!CanonicalDeclineCode::InsufficientFunds.is_retryable_on_other_pop());
        Ok(())
    }
}
