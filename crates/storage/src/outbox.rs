//! Transactional outbox repository with `FOR UPDATE SKIP LOCKED` claiming and retry scheduling.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use domain::ids::{MerchantId, OutboxEventId};

use crate::error::StorageError;

/// Persisted delivery lifecycle status of an outbox event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OutboxStatus {
    /// Queued and eligible for claim once `next_attempt_at <= now()`.
    Pending,
    /// Currently claimed by a worker for outbound delivery.
    Processing,
    /// Successfully delivered to all active subscribed endpoints (or no active endpoints).
    Delivered,
    /// Exhausted retry attempts and moved to dead-letter queue.
    DeadLetter,
}

impl OutboxStatus {
    /// Returns the canonical PostgreSQL enum string.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Processing => "PROCESSING",
            Self::Delivered => "DELIVERED",
            Self::DeadLetter => "DEAD_LETTER",
        }
    }
}

impl FromStr for OutboxStatus {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "PENDING" => Ok(Self::Pending),
            "PROCESSING" => Ok(Self::Processing),
            "DELIVERED" => Ok(Self::Delivered),
            "DEAD_LETTER" => Ok(Self::DeadLetter),
            other => Err(StorageError::InvalidData(format!(
                "unsupported outbox_status: {other}"
            ))),
        }
    }
}

/// Persisted row from `outbox_events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxEventRow {
    /// Unique outbox event ID.
    pub id: OutboxEventId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Canonical event name (e.g. `payment_intent.succeeded`).
    pub event_type: String,
    /// Aggregate entity UUID (e.g. `payment_intent_id` or `refund_id`).
    pub aggregate_id: Uuid,
    /// Event JSON payload.
    pub payload: serde_json::Value,
    /// Current outbox status.
    pub status: OutboxStatus,
    /// Number of delivery attempts recorded so far.
    pub attempts: i32,
    /// Scheduled timestamp for the next delivery attempt.
    pub next_attempt_at: OffsetDateTime,
    /// Diagnostic error from the most recent failed attempt, if any.
    pub last_error: Option<String>,
    /// Timestamp when delivery completed, if `Delivered`.
    pub delivered_at: Option<OffsetDateTime>,
    /// Row creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Inserts a new `PENDING` outbox event inside the caller's database transaction.
pub async fn enqueue_event(
    tx: &mut Transaction<'_, Postgres>,
    merchant_id: MerchantId,
    event_type: &str,
    aggregate_id: Uuid,
    payload: serde_json::Value,
) -> Result<OutboxEventId, StorageError> {
    let event_id = OutboxEventId::new();
    sqlx::query!(
        r#"
        INSERT INTO outbox_events (
            id,
            merchant_id,
            event_type,
            aggregate_id,
            payload,
            status,
            attempts,
            next_attempt_at
        )
        VALUES ($1, $2, $3, $4, $5, 'PENDING'::outbox_status, 0, now())
        "#,
        event_id.into_uuid(),
        merchant_id.into_uuid(),
        event_type,
        aggregate_id,
        payload
    )
    .execute(&mut **tx)
    .await?;

    Ok(event_id)
}

/// Atomically claims up to `batch_size` due `PENDING` outbox events using `FOR UPDATE SKIP LOCKED`
/// and transitions them to `PROCESSING`.
pub async fn claim_pending_events(
    pool: &PgPool,
    batch_size: i64,
) -> Result<Vec<OutboxEventRow>, StorageError> {
    let bounded_limit = batch_size.clamp(1, 500);

    let rows = sqlx::query!(
        r#"
        WITH claimed AS (
            SELECT id
            FROM outbox_events
            WHERE status = 'PENDING'::outbox_status
              AND next_attempt_at <= now()
            ORDER BY created_at ASC
            LIMIT $1
            FOR UPDATE SKIP LOCKED
        )
        UPDATE outbox_events oe
        SET status = 'PROCESSING'::outbox_status,
            updated_at = now()
        FROM claimed
        WHERE oe.id = claimed.id
        RETURNING
            oe.id,
            oe.merchant_id,
            oe.event_type,
            oe.aggregate_id,
            oe.payload,
            oe.status::text AS "status!",
            oe.attempts,
            oe.next_attempt_at,
            oe.last_error,
            oe.delivered_at,
            oe.created_at,
            oe.updated_at
        "#,
        bounded_limit
    )
    .fetch_all(pool)
    .await?;

    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        events.push(OutboxEventRow {
            id: OutboxEventId::from_uuid(row.id),
            merchant_id: MerchantId::from_uuid(row.merchant_id),
            event_type: row.event_type,
            aggregate_id: row.aggregate_id,
            payload: row.payload,
            status: OutboxStatus::from_str(&row.status)?,
            attempts: row.attempts,
            next_attempt_at: row.next_attempt_at,
            last_error: row.last_error,
            delivered_at: row.delivered_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    events.sort_by_key(|evt| evt.created_at);
    Ok(events)
}

/// Marks a claimed outbox event as `DELIVERED`.
pub async fn mark_delivered(pool: &PgPool, event_id: OutboxEventId) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE outbox_events
        SET status = 'DELIVERED'::outbox_status,
            delivered_at = now(),
            updated_at = now()
        WHERE id = $1
        "#,
        event_id.into_uuid()
    )
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Schedules a retry for an outbox event with an incremented attempt count and future `next_attempt_at`.
pub async fn schedule_retry(
    pool: &PgPool,
    event_id: OutboxEventId,
    attempts: i32,
    next_attempt_at: OffsetDateTime,
    last_error: &str,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE outbox_events
        SET status = 'PENDING'::outbox_status,
            attempts = $2,
            next_attempt_at = $3,
            last_error = $4,
            updated_at = now()
        WHERE id = $1
        "#,
        event_id.into_uuid(),
        attempts,
        next_attempt_at,
        last_error
    )
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Moves an outbox event to `DEAD_LETTER` after exhausting retry attempts.
pub async fn mark_dead_letter(
    pool: &PgPool,
    event_id: OutboxEventId,
    last_error: &str,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE outbox_events
        SET status = 'DEAD_LETTER'::outbox_status,
            attempts = attempts + 1,
            last_error = $2,
            updated_at = now()
        WHERE id = $1
        "#,
        event_id.into_uuid(),
        last_error
    )
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Requeues an outbox event for immediate manual replay, strictly scoped by `merchant_id`.
pub async fn requeue_for_manual_replay(
    pool: &PgPool,
    merchant_id: MerchantId,
    event_id: OutboxEventId,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE outbox_events
        SET status = 'PENDING'::outbox_status,
            attempts = 0,
            next_attempt_at = now(),
            last_error = NULL,
            updated_at = now()
        WHERE id = $1
          AND merchant_id = $2
        "#,
        event_id.into_uuid(),
        merchant_id.into_uuid()
    )
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}
