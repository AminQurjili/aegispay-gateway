//! Stripe-grade HTTP idempotency extractor and execution wrapper.

use std::future::Future;

use axum::{
    Json,
    body::Bytes,
    extract::{FromRequest, FromRequestParts, Request, rejection::BytesRejection},
    http::{HeaderName, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use domain::ids::MerchantId;
use serde::de::DeserializeOwned;
use sqlx::PgPool;
use storage::idempotency::{
    IdempotencyState, begin_idempotent_request, complete_idempotent_request, hash_request_payload,
    mark_failed_retryable,
};

use crate::errors::ApiError;

/// Canonical HTTP header name for Stripe-grade request idempotency.
pub const IDEMPOTENCY_KEY_HEADER: HeaderName = HeaderName::from_static("idempotency-key");

const IDEMPOTENCY_LOCK_TTL_SECS: i64 = 30;
const MAX_IDEMPOTENCY_KEY_LEN: usize = 256;

/// Required `Idempotency-Key` header extractor (`400 Bad Request` if missing or blank).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyKeyHeader(pub String);

impl<S> FromRequestParts<S> for IdempotencyKeyHeader
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let raw = parts
            .headers
            .get(&IDEMPOTENCY_KEY_HEADER)
            .ok_or_else(|| {
                ApiError::bad_request(
                    "MISSING_IDEMPOTENCY_KEY",
                    "Idempotency-Key header is required for this endpoint",
                )
            })?
            .to_str()
            .map_err(|_| {
                ApiError::bad_request(
                    "INVALID_IDEMPOTENCY_KEY",
                    "Idempotency-Key header must be valid ASCII/UTF-8",
                )
            })?
            .trim();

        if raw.is_empty() || raw.len() > MAX_IDEMPOTENCY_KEY_LEN {
            return Err(ApiError::bad_request(
                "INVALID_IDEMPOTENCY_KEY",
                "Idempotency-Key must be between 1 and 256 characters",
            ));
        }

        Ok(Self(raw.to_owned()))
    }
}

/// Optional `Idempotency-Key` header extractor (validates format when supplied).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionalIdempotencyKeyHeader(pub Option<String>);

impl<S> FromRequestParts<S> for OptionalIdempotencyKeyHeader
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Some(header_val) = parts.headers.get(&IDEMPOTENCY_KEY_HEADER) else {
            return Ok(Self(None));
        };

        let raw = header_val
            .to_str()
            .map_err(|_| {
                ApiError::bad_request(
                    "INVALID_IDEMPOTENCY_KEY",
                    "Idempotency-Key header must be valid ASCII/UTF-8",
                )
            })?
            .trim();

        if raw.is_empty() || raw.len() > MAX_IDEMPOTENCY_KEY_LEN {
            return Err(ApiError::bad_request(
                "INVALID_IDEMPOTENCY_KEY",
                "Idempotency-Key must be between 1 and 256 characters",
            ));
        }

        Ok(Self(Some(raw.to_owned())))
    }
}

/// JSON request extractor that accepts an empty body (falling back to `T::default()`).
#[derive(Debug, Clone)]
pub struct OptionalApiJson<T> {
    /// Deserialized request DTO (or `T::default()` when body is empty).
    pub value: T,
    /// Raw bytes received (empty slice when omitted).
    pub raw_bytes: Bytes,
}

impl<S, T> FromRequest<S> for OptionalApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Default,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        if let Some(ct) = req.headers().get(header::CONTENT_TYPE) {
            let ct_str = ct.to_str().unwrap_or("");
            let mime_part = ct_str.split(';').next().unwrap_or("").trim();
            if !mime_part.is_empty()
                && !mime_part.eq_ignore_ascii_case("application/json")
                && !mime_part.ends_with("+json")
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

        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Self {
                value: T::default(),
                raw_bytes: bytes,
            });
        }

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

/// Executes an idempotent mutating operation using PostgreSQL `idempotency_keys`.
pub async fn execute_idempotent<F, Fut>(
    pool: &PgPool,
    merchant_id: MerchantId,
    endpoint: &str,
    idempotency_key: &str,
    payload_bytes: &[u8],
    op: F,
) -> Result<Response, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<(StatusCode, serde_json::Value), ApiError>>,
{
    let request_hash = hash_request_payload(payload_bytes);
    let state = begin_idempotent_request(
        pool,
        merchant_id,
        endpoint,
        idempotency_key,
        &request_hash,
        IDEMPOTENCY_LOCK_TTL_SECS,
    )
    .await?;

    match state {
        IdempotencyState::ReplayCompleted { status_code, body } => {
            let status_u16 = u16::try_from(status_code).unwrap_or(200);
            let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::OK);
            Ok((status, Json(body)).into_response())
        }
        IdempotencyState::InProgressConflict => Err(ApiError::conflict(
            "IDEMPOTENCY_IN_PROGRESS",
            "A request with this Idempotency-Key is currently in progress",
        )),
        IdempotencyState::PayloadHashMismatch => Err(ApiError::unprocessable(
            "IDEMPOTENCY_PAYLOAD_MISMATCH",
            "Idempotency-Key was previously used with a different request payload",
        )),
        IdempotencyState::AcquiredNew | IdempotencyState::RecoveredStaleLock { .. } => {
            match op().await {
                Ok((status, body)) => {
                    let status_i16 = i16::try_from(status.as_u16()).unwrap_or(200);
                    let mut tx = pool.begin().await.map_err(|err| {
                        tracing::error!(error = %err, "failed to begin idempotency completion tx");
                        ApiError::internal("Failed to persist idempotency result")
                    })?;
                    complete_idempotent_request(
                        &mut tx,
                        merchant_id,
                        endpoint,
                        idempotency_key,
                        status_i16,
                        body.clone(),
                    )
                    .await?;
                    tx.commit().await.map_err(|err| {
                        tracing::error!(error = %err, "failed to commit idempotency completion tx");
                        ApiError::internal("Failed to commit idempotency result")
                    })?;
                    Ok((status, Json(body)).into_response())
                }
                Err(err) => {
                    if let Err(mark_err) =
                        mark_failed_retryable(pool, merchant_id, endpoint, idempotency_key).await
                    {
                        tracing::warn!(
                            error = %mark_err,
                            endpoint = %endpoint,
                            "failed to mark idempotency key as FAILED_RETRYABLE"
                        );
                    }
                    Err(err)
                }
            }
        }
    }
}
