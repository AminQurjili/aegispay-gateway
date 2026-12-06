//! Merchant webhook endpoint and delivery attempt repositories.

use serde::{Deserialize, Serialize};
use sqlx::{PgExecutor, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;

use domain::ids::{MerchantId, OutboxEventId, WebhookEndpointId};
use domain::secrets::Redacted;

use crate::error::StorageError;

/// Persisted merchant webhook endpoint configuration.
///
/// The signing secret is wrapped in [`Redacted`] so it is never leaked via `Debug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookEndpointRow {
    /// Endpoint ID.
    pub id: WebhookEndpointId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Target HTTPS/HTTP callback URL.
    pub url: String,
    /// Encrypted/stored signing secret (`whsec_...`).
    pub signing_secret_encrypted: Redacted<String>,
    /// Subscribed event types (or `["*"]` wildcard).
    pub enabled_events: Vec<String>,
    /// Whether deliveries should be sent to this endpoint.
    pub is_active: bool,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Parameters for creating a new merchant webhook endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWebhookEndpoint {
    /// Optional explicit endpoint ID (generates UUIDv7 if `None`).
    pub id: Option<WebhookEndpointId>,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Destination callback URL.
    pub url: String,
    /// Encrypted signing secret (`whsec_...`) wrapped in [`Redacted`].
    pub signing_secret_encrypted: Redacted<String>,
    /// Subscribed event patterns.
    pub enabled_events: Vec<String>,
    /// Initial active state.
    pub is_active: bool,
}

/// Persisted delivery attempt log entry from `webhook_deliveries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookDeliveryRow {
    /// Delivery record ID.
    pub id: Uuid,
    /// Associated outbox event ID.
    pub outbox_event_id: OutboxEventId,
    /// Target webhook endpoint ID.
    pub webhook_endpoint_id: WebhookEndpointId,
    /// 1-based attempt number.
    pub attempt_number: i32,
    /// HTTP status code returned by the merchant endpoint, if received.
    pub http_status: Option<i16>,
    /// Excerpt of the HTTP response body (capped before persistence).
    pub response_body_excerpt: Option<String>,
    /// Round-trip HTTP latency in milliseconds, if measured.
    pub latency_ms: Option<i32>,
    /// Whether the delivery succeeded (`2xx`).
    pub succeeded: bool,
    /// Transport or timeout error summary, if any.
    pub error_message: Option<String>,
    /// Attempt timestamp.
    pub created_at: OffsetDateTime,
}

/// Parameters for recording a webhook delivery attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWebhookDelivery {
    /// Optional explicit delivery ID (generates UUIDv7 if `None`).
    pub id: Option<Uuid>,
    /// Outbox event being delivered.
    pub outbox_event_id: OutboxEventId,
    /// Target webhook endpoint.
    pub webhook_endpoint_id: WebhookEndpointId,
    /// 1-based attempt number (`> 0`).
    pub attempt_number: i32,
    /// HTTP status code, if an HTTP response was received.
    pub http_status: Option<i16>,
    /// Response body excerpt (truncated to <= 1024 bytes when stored).
    pub response_body_excerpt: Option<String>,
    /// Observed latency in milliseconds.
    pub latency_ms: Option<i32>,
    /// Whether delivery succeeded.
    pub succeeded: bool,
    /// Error message when `succeeded == false`.
    pub error_message: Option<String>,
}

/// Lists active webhook endpoints for `merchant_id` subscribed to `event_type` (or `*`).
pub async fn list_active_endpoints_for_merchant_event<'e>(
    executor: impl PgExecutor<'e>,
    merchant_id: MerchantId,
    event_type: &str,
) -> Result<Vec<WebhookEndpointRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            merchant_id,
            url,
            signing_secret_encrypted,
            enabled_events,
            is_active,
            created_at,
            updated_at
        FROM webhook_endpoints
        WHERE merchant_id = $1
          AND is_active = TRUE
          AND ($2 = ANY(enabled_events) OR '*' = ANY(enabled_events))
        ORDER BY created_at ASC
        "#,
        merchant_id.into_uuid(),
        event_type
    )
    .fetch_all(executor)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| WebhookEndpointRow {
            id: WebhookEndpointId::from_uuid(r.id),
            merchant_id: MerchantId::from_uuid(r.merchant_id),
            url: r.url,
            signing_secret_encrypted: Redacted::new(r.signing_secret_encrypted),
            enabled_events: r.enabled_events,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
        .collect())
}

/// Lists all webhook endpoints belonging to `merchant_id`.
pub async fn list_endpoints_for_merchant<'e>(
    executor: impl PgExecutor<'e>,
    merchant_id: MerchantId,
) -> Result<Vec<WebhookEndpointRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            merchant_id,
            url,
            signing_secret_encrypted,
            enabled_events,
            is_active,
            created_at,
            updated_at
        FROM webhook_endpoints
        WHERE merchant_id = $1
        ORDER BY created_at DESC
        "#,
        merchant_id.into_uuid()
    )
    .fetch_all(executor)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| WebhookEndpointRow {
            id: WebhookEndpointId::from_uuid(r.id),
            merchant_id: MerchantId::from_uuid(r.merchant_id),
            url: r.url,
            signing_secret_encrypted: Redacted::new(r.signing_secret_encrypted),
            enabled_events: r.enabled_events,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
        .collect())
}

/// Creates a new webhook endpoint for a merchant tenant.
pub async fn create_endpoint<'e>(
    executor: impl PgExecutor<'e>,
    params: &NewWebhookEndpoint,
) -> Result<WebhookEndpointRow, StorageError> {
    let id = params.id.unwrap_or_default();
    let row = sqlx::query!(
        r#"
        INSERT INTO webhook_endpoints (
            id,
            merchant_id,
            url,
            signing_secret_encrypted,
            enabled_events,
            is_active
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING
            id,
            merchant_id,
            url,
            signing_secret_encrypted,
            enabled_events,
            is_active,
            created_at,
            updated_at
        "#,
        id.into_uuid(),
        params.merchant_id.into_uuid(),
        &params.url,
        params.signing_secret_encrypted.expose(),
        &params.enabled_events,
        params.is_active
    )
    .fetch_one(executor)
    .await?;

    Ok(WebhookEndpointRow {
        id: WebhookEndpointId::from_uuid(row.id),
        merchant_id: MerchantId::from_uuid(row.merchant_id),
        url: row.url,
        signing_secret_encrypted: Redacted::new(row.signing_secret_encrypted),
        enabled_events: row.enabled_events,
        is_active: row.is_active,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Enables or disables a webhook endpoint, strictly scoped by `merchant_id` (anti-IDOR).
pub async fn toggle_endpoint<'e>(
    executor: impl PgExecutor<'e>,
    merchant_id: MerchantId,
    endpoint_id: WebhookEndpointId,
    is_active: bool,
) -> Result<WebhookEndpointRow, StorageError> {
    let row = sqlx::query!(
        r#"
        UPDATE webhook_endpoints
        SET is_active = $3,
            updated_at = now()
        WHERE id = $1
          AND merchant_id = $2
        RETURNING
            id,
            merchant_id,
            url,
            signing_secret_encrypted,
            enabled_events,
            is_active,
            created_at,
            updated_at
        "#,
        endpoint_id.into_uuid(),
        merchant_id.into_uuid(),
        is_active
    )
    .fetch_optional(executor)
    .await?
    .ok_or(StorageError::NotFound)?;

    Ok(WebhookEndpointRow {
        id: WebhookEndpointId::from_uuid(row.id),
        merchant_id: MerchantId::from_uuid(row.merchant_id),
        url: row.url,
        signing_secret_encrypted: Redacted::new(row.signing_secret_encrypted),
        enabled_events: row.enabled_events,
        is_active: row.is_active,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Persists a single webhook delivery attempt record.
pub async fn record_delivery<'e>(
    executor: impl PgExecutor<'e>,
    delivery: &NewWebhookDelivery,
) -> Result<WebhookDeliveryRow, StorageError> {
    let id = delivery.id.unwrap_or_else(Uuid::now_v7);
    let excerpt = delivery.response_body_excerpt.as_deref().map(|body| {
        if body.len() > 1024 {
            let mut end = 1024;
            while !body.is_char_boundary(end) && end > 0 {
                end -= 1;
            }
            body.get(..end).unwrap_or("")
        } else {
            body
        }
    });

    let row = sqlx::query!(
        r#"
        INSERT INTO webhook_deliveries (
            id,
            outbox_event_id,
            webhook_endpoint_id,
            attempt_number,
            http_status,
            response_body_excerpt,
            latency_ms,
            succeeded,
            error_message
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING
            id,
            outbox_event_id,
            webhook_endpoint_id,
            attempt_number,
            http_status,
            response_body_excerpt,
            latency_ms,
            succeeded,
            error_message,
            created_at
        "#,
        id,
        delivery.outbox_event_id.into_uuid(),
        delivery.webhook_endpoint_id.into_uuid(),
        delivery.attempt_number,
        delivery.http_status,
        excerpt,
        delivery.latency_ms,
        delivery.succeeded,
        delivery.error_message.as_deref()
    )
    .fetch_one(executor)
    .await?;

    Ok(WebhookDeliveryRow {
        id: row.id,
        outbox_event_id: OutboxEventId::from_uuid(row.outbox_event_id),
        webhook_endpoint_id: WebhookEndpointId::from_uuid(row.webhook_endpoint_id),
        attempt_number: row.attempt_number,
        http_status: row.http_status,
        response_body_excerpt: row.response_body_excerpt,
        latency_ms: row.latency_ms,
        succeeded: row.succeeded,
        error_message: row.error_message,
        created_at: row.created_at,
    })
}

/// Lists recent webhook delivery attempts scoped strictly to `merchant_id`.
pub async fn list_deliveries_for_merchant(
    pool: &PgPool,
    merchant_id: MerchantId,
    limit: i64,
    offset: i64,
) -> Result<Vec<WebhookDeliveryRow>, StorageError> {
    let bounded_limit = limit.clamp(1, 200);
    let bounded_offset = offset.max(0);

    let rows = sqlx::query!(
        r#"
        SELECT
            wd.id,
            wd.outbox_event_id,
            wd.webhook_endpoint_id,
            wd.attempt_number,
            wd.http_status,
            wd.response_body_excerpt,
            wd.latency_ms,
            wd.succeeded,
            wd.error_message,
            wd.created_at
        FROM webhook_deliveries wd
        INNER JOIN webhook_endpoints we ON we.id = wd.webhook_endpoint_id
        WHERE we.merchant_id = $1
        ORDER BY wd.created_at DESC
        LIMIT $2 OFFSET $3
        "#,
        merchant_id.into_uuid(),
        bounded_limit,
        bounded_offset
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| WebhookDeliveryRow {
            id: r.id,
            outbox_event_id: OutboxEventId::from_uuid(r.outbox_event_id),
            webhook_endpoint_id: WebhookEndpointId::from_uuid(r.webhook_endpoint_id),
            attempt_number: r.attempt_number,
            http_status: r.http_status,
            response_body_excerpt: r.response_body_excerpt,
            latency_ms: r.latency_ms,
            succeeded: r.succeeded,
            error_message: r.error_message,
            created_at: r.created_at,
        })
        .collect())
}

/// Fetches a single webhook delivery attempt scoped strictly to `merchant_id` (anti-IDOR).
pub async fn get_delivery_for_merchant<'e>(
    executor: impl PgExecutor<'e>,
    merchant_id: MerchantId,
    delivery_id: Uuid,
) -> Result<Option<WebhookDeliveryRow>, StorageError> {
    let row = sqlx::query!(
        r#"
        SELECT
            wd.id,
            wd.outbox_event_id,
            wd.webhook_endpoint_id,
            wd.attempt_number,
            wd.http_status,
            wd.response_body_excerpt,
            wd.latency_ms,
            wd.succeeded,
            wd.error_message,
            wd.created_at
        FROM webhook_deliveries wd
        INNER JOIN webhook_endpoints we ON we.id = wd.webhook_endpoint_id
        WHERE wd.id = $1
          AND we.merchant_id = $2
        "#,
        delivery_id,
        merchant_id.into_uuid()
    )
    .fetch_optional(executor)
    .await?;

    Ok(row.map(|r| WebhookDeliveryRow {
        id: r.id,
        outbox_event_id: OutboxEventId::from_uuid(r.outbox_event_id),
        webhook_endpoint_id: WebhookEndpointId::from_uuid(r.webhook_endpoint_id),
        attempt_number: r.attempt_number,
        http_status: r.http_status,
        response_body_excerpt: r.response_body_excerpt,
        latency_ms: r.latency_ms,
        succeeded: r.succeeded,
        error_message: r.error_message,
        created_at: r.created_at,
    }))
}
