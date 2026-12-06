//! Stripe-grade concurrency-safe idempotency engine backed by PostgreSQL.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use time::{Duration, OffsetDateTime};

use domain::ids::MerchantId;

use crate::error::StorageError;

/// Outcome of acquiring or inspecting an idempotency key lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdempotencyState {
    /// Fresh key (or previously `FAILED_RETRYABLE`) acquired; caller may execute the request.
    AcquiredNew,
    /// Request already completed previously; return the cached status code and JSON body.
    ReplayCompleted {
        /// Cached HTTP status code.
        status_code: i16,
        /// Cached JSON response body.
        body: serde_json::Value,
    },
    /// Another worker currently holds an active lock on this key.
    InProgressConflict,
    /// Same idempotency key was reused with a different request payload hash.
    PayloadHashMismatch,
    /// Previous holder's lock expired (`locked_until <= now`); caller recovered the lock.
    RecoveredStaleLock {
        /// Last checkpoint reached before the previous worker stalled/crashed.
        recovery_point: Option<String>,
    },
}

/// Computes a deterministic SHA-256 request payload digest for idempotency comparison.
#[must_use]
pub fn hash_request_payload(payload: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(payload);
    hasher.finalize().into()
}

/// Atomically acquires or inspects an idempotency record for `(merchant_id, endpoint, key)`.
///
/// Uses `INSERT ... ON CONFLICT DO NOTHING` followed by `SELECT ... FOR UPDATE` inside a short
/// transaction so concurrent requests serialize cleanly without race conditions.
pub async fn begin_idempotent_request(
    pool: &PgPool,
    merchant_id: MerchantId,
    endpoint: &str,
    key: &str,
    request_hash: &[u8],
    lock_ttl_secs: i64,
) -> Result<IdempotencyState, StorageError> {
    if endpoint.trim().is_empty() || key.trim().is_empty() {
        return Err(StorageError::InvalidData(
            "endpoint and idempotency key must be non-empty".to_owned(),
        ));
    }
    if lock_ttl_secs <= 0 {
        return Err(StorageError::InvalidData(
            "lock_ttl_secs must be positive".to_owned(),
        ));
    }

    let now = OffsetDateTime::now_utc();
    let locked_until = now + Duration::seconds(lock_ttl_secs);
    let merchant_uuid = merchant_id.into_uuid();

    let mut tx = pool.begin().await?;

    let insert_result = sqlx::query!(
        r#"
        INSERT INTO idempotency_keys (
            merchant_id,
            endpoint,
            idempotency_key,
            request_hash,
            status,
            locked_until,
            created_at,
            updated_at
        )
        VALUES ($1, $2, $3, $4, 'IN_PROGRESS'::idempotency_status, $5, $6, $6)
        ON CONFLICT (merchant_id, endpoint, idempotency_key) DO NOTHING
        "#,
        merchant_uuid,
        endpoint,
        key,
        request_hash,
        locked_until,
        now
    )
    .execute(&mut *tx)
    .await?;

    if insert_result.rows_affected() == 1 {
        tx.commit().await?;
        return Ok(IdempotencyState::AcquiredNew);
    }

    let existing = sqlx::query!(
        r#"
        SELECT
            request_hash,
            status::text AS "status!",
            recovery_point,
            response_code,
            response_body,
            locked_until
        FROM idempotency_keys
        WHERE merchant_id = $1
          AND endpoint = $2
          AND idempotency_key = $3
        FOR UPDATE
        "#,
        merchant_uuid,
        endpoint,
        key
    )
    .fetch_one(&mut *tx)
    .await?;

    if existing.request_hash.as_slice() != request_hash {
        tx.commit().await?;
        return Ok(IdempotencyState::PayloadHashMismatch);
    }

    match existing.status.as_str() {
        "COMPLETED" => {
            let status_code = existing.response_code.ok_or_else(|| {
                StorageError::InvalidData("completed idempotency row missing response_code".into())
            })?;
            let body = existing.response_body.ok_or_else(|| {
                StorageError::InvalidData("completed idempotency row missing response_body".into())
            })?;
            tx.commit().await?;
            Ok(IdempotencyState::ReplayCompleted { status_code, body })
        }
        "FAILED_RETRYABLE" => {
            sqlx::query!(
                r#"
                UPDATE idempotency_keys
                SET status = 'IN_PROGRESS'::idempotency_status,
                    recovery_point = NULL,
                    response_code = NULL,
                    response_body = NULL,
                    locked_until = $4,
                    updated_at = $5
                WHERE merchant_id = $1
                  AND endpoint = $2
                  AND idempotency_key = $3
                "#,
                merchant_uuid,
                endpoint,
                key,
                locked_until,
                now
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(IdempotencyState::AcquiredNew)
        }
        "IN_PROGRESS" => {
            if existing.locked_until > now {
                tx.commit().await?;
                Ok(IdempotencyState::InProgressConflict)
            } else {
                sqlx::query!(
                    r#"
                    UPDATE idempotency_keys
                    SET locked_until = $4,
                        updated_at = $5
                    WHERE merchant_id = $1
                      AND endpoint = $2
                      AND idempotency_key = $3
                    "#,
                    merchant_uuid,
                    endpoint,
                    key,
                    locked_until,
                    now
                )
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                Ok(IdempotencyState::RecoveredStaleLock {
                    recovery_point: existing.recovery_point,
                })
            }
        }
        other => Err(StorageError::InvalidData(format!(
            "unsupported idempotency_status: {other}"
        ))),
    }
}

/// Records an intermediate checkpoint on an in-progress idempotency key for crash recovery.
pub async fn advance_recovery_point(
    pool: &PgPool,
    merchant_id: MerchantId,
    endpoint: &str,
    key: &str,
    point: &str,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE idempotency_keys
        SET recovery_point = $4,
            updated_at = now()
        WHERE merchant_id = $1
          AND endpoint = $2
          AND idempotency_key = $3
          AND status = 'IN_PROGRESS'::idempotency_status
        "#,
        merchant_id.into_uuid(),
        endpoint,
        key,
        point
    )
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Finalizes an idempotency record inside the caller's atomic transaction with its cached response.
pub async fn complete_idempotent_request(
    tx: &mut Transaction<'_, Postgres>,
    merchant_id: MerchantId,
    endpoint: &str,
    key: &str,
    status_code: i16,
    response_body: serde_json::Value,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE idempotency_keys
        SET status = 'COMPLETED'::idempotency_status,
            response_code = $4,
            response_body = $5,
            updated_at = now()
        WHERE merchant_id = $1
          AND endpoint = $2
          AND idempotency_key = $3
        "#,
        merchant_id.into_uuid(),
        endpoint,
        key,
        status_code,
        response_body
    )
    .execute(&mut **tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Marks an in-progress idempotency key as `FAILED_RETRYABLE` after an unexpected pre-commit error.
pub async fn mark_failed_retryable(
    pool: &PgPool,
    merchant_id: MerchantId,
    endpoint: &str,
    key: &str,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE idempotency_keys
        SET status = 'FAILED_RETRYABLE'::idempotency_status,
            updated_at = now()
        WHERE merchant_id = $1
          AND endpoint = $2
          AND idempotency_key = $3
          AND status = 'IN_PROGRESS'::idempotency_status
        "#,
        merchant_id.into_uuid(),
        endpoint,
        key
    )
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}
