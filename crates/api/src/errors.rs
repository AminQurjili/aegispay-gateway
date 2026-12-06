//! RFC 9457 Problem Details error responses and safe JSON body extraction.

use axum::{
    Json,
    body::Bytes,
    extract::{FromRequest, Request, rejection::BytesRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use domain::connector::{ConnectorError, ParseDeclineCodeError};
use domain::ids::IdError;
use domain::intent::IntentError;
use domain::money::MoneyError;
use ledger::LedgerError;
use routing::PaymentServiceError;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use storage::StorageError;
use utoipa::ToSchema;

/// Canonical RFC 9457 Problem Details JSON envelope returned by all API error responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProblemDetails {
    /// URI reference identifying the problem type.
    #[serde(rename = "type")]
    pub problem_type: String,
    /// Short, human-readable summary of the problem type.
    pub title: String,
    /// HTTP status code.
    pub status: u16,
    /// Human-readable explanation specific to this occurrence (never contains SQL/stack traces/PAN).
    pub detail: String,
    /// Request path identifying the specific occurrence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// Correlation `X-Request-Id` UUIDv7 for support and tracing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Stable machine-readable AegisPay error code.
    pub code: String,
}

/// Structured HTTP error converted into an RFC 9457 `application/problem+json` response.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// HTTP status code.
    pub status: StatusCode,
    /// RFC 9457 `type` URI.
    pub problem_type: &'static str,
    /// RFC 9457 `title`.
    pub title: &'static str,
    /// Sanitized human-readable detail message.
    pub detail: String,
    /// Stable machine-readable error code.
    pub code: &'static str,
    /// Optional `Retry-After` header duration in seconds (for `429`).
    pub retry_after_secs: Option<u64>,
}

impl ApiError {
    /// Constructs a new [`ApiError`].
    #[must_use]
    pub fn new(
        status: StatusCode,
        problem_type: &'static str,
        title: &'static str,
        code: &'static str,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            status,
            problem_type,
            title,
            detail: detail.into(),
            code,
            retry_after_secs: None,
        }
    }

    /// `400 Bad Request`
    #[must_use]
    pub fn bad_request(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "https://aegispay.dev/errors/bad-request",
            "Bad Request",
            code,
            detail,
        )
    }

    /// `401 Unauthorized`
    #[must_use]
    pub fn unauthorized(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "https://aegispay.dev/errors/unauthorized",
            "Unauthorized",
            code,
            detail,
        )
    }

    /// `403 Forbidden`
    #[must_use]
    pub fn forbidden(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "https://aegispay.dev/errors/forbidden",
            "Forbidden",
            code,
            detail,
        )
    }

    /// `404 Not Found`
    #[must_use]
    pub fn not_found(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "https://aegispay.dev/errors/not-found",
            "Not Found",
            code,
            detail,
        )
    }

    /// `409 Conflict`
    #[must_use]
    pub fn conflict(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "https://aegispay.dev/errors/conflict",
            "Conflict",
            code,
            detail,
        )
    }

    /// `413 Payload Too Large`
    #[must_use]
    pub fn payload_too_large(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "https://aegispay.dev/errors/payload-too-large",
            "Payload Too Large",
            "PAYLOAD_TOO_LARGE",
            detail,
        )
    }

    /// `415 Unsupported Media Type`
    #[must_use]
    pub fn unsupported_media_type(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "https://aegispay.dev/errors/unsupported-media-type",
            "Unsupported Media Type",
            "UNSUPPORTED_MEDIA_TYPE",
            detail,
        )
    }

    /// `422 Unprocessable Entity`
    #[must_use]
    pub fn unprocessable(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "https://aegispay.dev/errors/unprocessable-entity",
            "Unprocessable Entity",
            code,
            detail,
        )
    }

    /// `429 Too Many Requests` with `Retry-After` seconds.
    #[must_use]
    pub fn rate_limited(retry_after_secs: u64, detail: impl Into<String>) -> Self {
        let mut err = Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "https://aegispay.dev/errors/rate-limited",
            "Too Many Requests",
            "RATE_LIMIT_EXCEEDED",
            detail,
        );
        err.retry_after_secs = Some(retry_after_secs.max(1));
        err
    }

    /// `502 Bad Gateway`
    #[must_use]
    pub fn bad_gateway(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "https://aegispay.dev/errors/bad-gateway",
            "Bad Gateway",
            code,
            detail,
        )
    }

    /// `503 Service Unavailable`
    #[must_use]
    pub fn service_unavailable(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "https://aegispay.dev/errors/service-unavailable",
            "Service Unavailable",
            code,
            detail,
        )
    }

    /// `504 Gateway Timeout`
    #[must_use]
    pub fn gateway_timeout(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "https://aegispay.dev/errors/gateway-timeout",
            "Gateway Timeout",
            code,
            detail,
        )
    }

    /// `500 Internal Server Error` (always uses a generic sanitized message).
    #[must_use]
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "https://aegispay.dev/errors/internal-error",
            "Internal Server Error",
            "INTERNAL_ERROR",
            detail,
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ProblemDetails {
            problem_type: self.problem_type.to_owned(),
            title: self.title.to_owned(),
            status: self.status.as_u16(),
            detail: self.detail,
            instance: None,
            request_id: None,
            code: self.code.to_owned(),
        };

        let mut response = (self.status, Json(body)).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );

        if let Some(secs) = self.retry_after_secs
            && let Ok(val) = HeaderValue::from_str(&secs.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, val);
        }

        response
    }
}

impl From<StorageError> for ApiError {
    fn from(err: StorageError) -> Self {
        match err {
            StorageError::NotFound => Self::not_found("NOT_FOUND", "Requested resource not found"),
            StorageError::ConcurrencyConflict => Self::conflict(
                "CONCURRENCY_CONFLICT",
                "Resource was modified concurrently; please retry",
            ),
            StorageError::UniqueViolation => Self::conflict(
                "RESOURCE_ALREADY_EXISTS",
                "A resource with the same unique key already exists",
            ),
            StorageError::ForeignKeyViolation => Self::unprocessable(
                "INVALID_REFERENCE",
                "Referenced parent resource does not exist",
            ),
            StorageError::InvalidData(msg) => Self::unprocessable("VALIDATION_ERROR", msg),
            StorageError::DatabaseError(_) => Self::internal("An internal storage error occurred"),
        }
    }
}

impl From<LedgerError> for ApiError {
    fn from(err: LedgerError) -> Self {
        match err {
            LedgerError::InsufficientBalance { .. } => {
                Self::unprocessable("INSUFFICIENT_LEDGER_BALANCE", err.to_string())
            }
            LedgerError::InvalidInput(msg) => Self::unprocessable("VALIDATION_ERROR", msg),
            LedgerError::Money(money_err) => Self::from(money_err),
            LedgerError::Database(_)
            | LedgerError::TooFewLegs { .. }
            | LedgerError::UnbalancedJournal { .. }
            | LedgerError::AccountNotFound { .. }
            | LedgerError::CurrencyMismatch { .. }
            | LedgerError::ArithmeticOverflow
            | LedgerError::InvalidPersistedValue(_) => {
                tracing::error!(error = %err, "internal ledger error");
                Self::internal("An internal ledger error occurred")
            }
        }
    }
}

impl From<MoneyError> for ApiError {
    fn from(err: MoneyError) -> Self {
        Self::unprocessable("INVALID_MONEY", err.to_string())
    }
}

impl From<IdError> for ApiError {
    fn from(err: IdError) -> Self {
        Self::unprocessable("INVALID_IDENTIFIER", err.to_string())
    }
}

impl From<IntentError> for ApiError {
    fn from(err: IntentError) -> Self {
        Self::unprocessable("DOMAIN_VALIDATION_ERROR", err.to_string())
    }
}

impl From<ParseDeclineCodeError> for ApiError {
    fn from(err: ParseDeclineCodeError) -> Self {
        Self::unprocessable("INVALID_DECLINE_CODE", err.to_string())
    }
}

impl From<PaymentServiceError> for ApiError {
    fn from(err: PaymentServiceError) -> Self {
        match err {
            PaymentServiceError::MerchantNotFound(_) => {
                Self::not_found("MERCHANT_NOT_FOUND", "Merchant not found")
            }
            PaymentServiceError::MerchantSuspended(_) => {
                Self::forbidden("MERCHANT_SUSPENDED", "Merchant account is suspended")
            }
            PaymentServiceError::MerchantNotActive { .. } => {
                Self::forbidden("MERCHANT_NOT_ACTIVE", "Merchant account is not active")
            }
            PaymentServiceError::IntentNotFound(_) => {
                Self::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found")
            }
            PaymentServiceError::IntentExpired { .. } => Self::unprocessable(
                "PAYMENT_INTENT_EXPIRED",
                "Payment intent has expired and can no longer be confirmed",
            ),
            PaymentServiceError::InvalidIntentState {
                current_status,
                expected,
                ..
            } => Self::conflict(
                "INVALID_INTENT_STATE",
                format!("Payment intent is in status {current_status}, expected {expected}"),
            ),
            PaymentServiceError::InvalidClientSecret => {
                Self::unauthorized("INVALID_CLIENT_SECRET", "Invalid checkout client_secret")
            }
            PaymentServiceError::MissingCardSummary => Self::unprocessable(
                "MISSING_CARD_SUMMARY",
                "Tokenized card metadata is required to confirm this payment intent",
            ),
            PaymentServiceError::NoHealthyPopAvailable { currency } => Self::service_unavailable(
                "NO_HEALTHY_POP_AVAILABLE",
                format!("No healthy upstream processor available for currency {currency}"),
            ),
            PaymentServiceError::ConnectorUnavailable { .. } => Self::service_unavailable(
                "CONNECTOR_UNAVAILABLE",
                "Requested upstream processor connector is unavailable",
            ),
            PaymentServiceError::MissingPopReference(_) => Self::unprocessable(
                "MISSING_POP_REFERENCE",
                "Payment intent has no upstream processor reference for this operation",
            ),
            PaymentServiceError::CaptureExceedsAuthorized { .. } => {
                Self::unprocessable("CAPTURE_EXCEEDS_AUTHORIZED", err.to_string())
            }
            PaymentServiceError::RefundExceedsCapturedAmount { .. } => {
                Self::unprocessable("REFUND_EXCEEDS_CAPTURED", err.to_string())
            }
            PaymentServiceError::UpstreamDeclined { message, .. } => {
                Self::unprocessable("UPSTREAM_DECLINED", message)
            }
            PaymentServiceError::TimeoutAmbiguous { .. } => Self::gateway_timeout(
                "UPSTREAM_TIMEOUT_AMBIGUOUS",
                "Upstream processor timed out; transaction is queued for reconciliation",
            ),
            PaymentServiceError::ConcurrencyConflict => Self::conflict(
                "CONCURRENCY_CONFLICT",
                "Payment intent was modified concurrently; please retry",
            ),
            PaymentServiceError::Domain(intent_err) => Self::from(intent_err),
            PaymentServiceError::Money(money_err) => Self::from(money_err),
            PaymentServiceError::Id(id_err) => Self::from(id_err),
            PaymentServiceError::Ledger(ledger_err) => Self::from(ledger_err),
            PaymentServiceError::Storage(storage_err) => Self::from(storage_err),
            PaymentServiceError::Connector(conn_err) => match conn_err {
                ConnectorError::Timeout => Self::gateway_timeout(
                    "CONNECTOR_TIMEOUT",
                    "Upstream processor request timed out",
                ),
                ConnectorError::UnsupportedOperation(msg) => {
                    Self::unprocessable("UNSUPPORTED_OPERATION", msg)
                }
                ConnectorError::Transport(_)
                | ConnectorError::InvalidResponse(_)
                | ConnectorError::VaultProxy(_)
                | ConnectorError::Configuration(_) => {
                    Self::bad_gateway("CONNECTOR_ERROR", "Upstream processor communication failed")
                }
            },
            PaymentServiceError::Configuration(_)
            | PaymentServiceError::Crypto(_)
            | PaymentServiceError::Database(_) => {
                tracing::error!(error = %err, "internal payment service error");
                Self::internal("An internal payment processing error occurred")
            }
        }
    }
}

/// JSON request extractor that preserves raw request bytes for idempotency payload hashing
/// and maps `413 Payload Too Large` and `422 Unprocessable Entity` into RFC 9457 responses.
#[derive(Debug, Clone)]
pub struct ApiJson<T> {
    /// Deserialized request DTO.
    pub value: T,
    /// Raw UTF-8 JSON bytes as received (used for deterministic idempotency hashing).
    pub raw_bytes: Bytes,
}

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        if let Some(ct) = req.headers().get(header::CONTENT_TYPE) {
            let ct_str = ct.to_str().unwrap_or("");
            let mime_part = ct_str.split(';').next().unwrap_or("").trim();
            if !mime_part.eq_ignore_ascii_case("application/json") && !mime_part.ends_with("+json")
            {
                return Err(ApiError::unsupported_media_type(
                    "Content-Type must be application/json",
                ));
            }
        }

        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|err| match err {
                BytesRejection::FailedToBufferBody(inner) => {
                    let msg = inner.body_text();
                    if msg.to_ascii_lowercase().contains("length limit") {
                        ApiError::payload_too_large("Request body exceeds the 64 KB size limit")
                    } else {
                        ApiError::bad_request("INVALID_REQUEST_BODY", "Failed to read request body")
                    }
                }
                _ => ApiError::bad_request("INVALID_REQUEST_BODY", "Failed to read request body"),
            })?;

        let value: T = serde_json::from_slice(&bytes).map_err(|err| {
            if err.is_syntax() || err.is_eof() {
                ApiError::bad_request("INVALID_JSON", format!("Malformed JSON payload: {err}"))
            } else {
                ApiError::unprocessable(
                    "VALIDATION_ERROR",
                    format!("Invalid request payload: {err}"),
                )
            }
        })?;

        Ok(Self {
            value,
            raw_bytes: bytes,
        })
    }
}
