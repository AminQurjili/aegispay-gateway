//! Append-only immutable security and administrative audit log repository.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor, PgPool, Postgres, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

use domain::ids::UserId;

use crate::error::StorageError;

/// Parameters for appending an immutable record into `audit_logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    /// Authenticated actor user ID (`None` for automated background/system actions).
    pub actor_user_id: Option<UserId>,
    /// Role or system principal identifier (e.g. `SUPER_ADMIN`, `SYSTEM_RECON`).
    pub actor_role: String,
    /// Client IP address if triggered via HTTP.
    pub actor_ip: Option<String>,
    /// Client User-Agent header if triggered via HTTP.
    pub actor_user_agent: Option<String>,
    /// Canonical action name (e.g. `merchant.config_updated`, `recon.manual_resolved`).
    pub action: String,
    /// Target resource type (e.g. `merchant`, `pop_config`, `payment_intent`).
    pub resource_type: String,
    /// Target resource identifier, if applicable.
    pub resource_id: Option<String>,
    /// Structured JSON diff / metadata (must never contain raw PAN/CVV or secrets).
    pub diff: serde_json::Value,
}

/// Persisted row from `audit_logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct AuditLogRow {
    /// Audit record ID.
    pub id: Uuid,
    /// Actor user ID, if triggered by a user.
    pub actor_user_id: Option<Uuid>,
    /// Role or principal label.
    pub actor_role: String,
    /// Actor IP address, if recorded.
    pub actor_ip: Option<String>,
    /// Actor user-agent, if recorded.
    pub actor_user_agent: Option<String>,
    /// Action performed.
    pub action: String,
    /// Resource type affected.
    pub resource_type: String,
    /// Resource identifier affected.
    pub resource_id: Option<String>,
    /// Change diff / metadata JSON.
    pub diff: serde_json::Value,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
}

/// Optional filters for querying `audit_logs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLogFilter {
    /// Filter by actor user ID.
    pub actor_user_id: Option<UserId>,
    /// Filter by exact action name.
    pub action: Option<String>,
    /// Filter by resource type.
    pub resource_type: Option<String>,
    /// Filter by resource ID.
    pub resource_id: Option<String>,
    /// Maximum number of rows (`1..=200`).
    pub limit: i64,
    /// Pagination offset (`>= 0`).
    pub offset: i64,
}

impl Default for AuditLogFilter {
    fn default() -> Self {
        Self {
            actor_user_id: None,
            action: None,
            resource_type: None,
            resource_id: None,
            limit: 50,
            offset: 0,
        }
    }
}

/// Appends a single immutable audit record inside a pool or active transaction.
pub async fn append_audit_log<'e>(
    executor: impl PgExecutor<'e>,
    entry: &AuditEntry,
) -> Result<Uuid, StorageError> {
    let id = Uuid::now_v7();
    let actor_user_uuid = entry.actor_user_id.map(UserId::into_uuid);

    sqlx::query!(
        r#"
        INSERT INTO audit_logs (
            id,
            actor_user_id,
            actor_role,
            actor_ip,
            actor_user_agent,
            action,
            resource_type,
            resource_id,
            diff
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        "#,
        id,
        actor_user_uuid,
        &entry.actor_role,
        entry.actor_ip.as_deref(),
        entry.actor_user_agent.as_deref(),
        &entry.action,
        &entry.resource_type,
        entry.resource_id.as_deref(),
        &entry.diff
    )
    .execute(executor)
    .await?;

    Ok(id)
}

/// Lists audit log entries matching `filter`, ordered newest-first.
pub async fn list_audit_logs(
    pool: &PgPool,
    filter: &AuditLogFilter,
) -> Result<Vec<AuditLogRow>, StorageError> {
    let bounded_limit = filter.limit.clamp(1, 200);
    let bounded_offset = filter.offset.max(0);

    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT id, actor_user_id, actor_role, actor_ip, actor_user_agent, action, resource_type, resource_id, diff, created_at FROM audit_logs WHERE 1=1",
    );

    if let Some(actor_user_id) = filter.actor_user_id {
        qb.push(" AND actor_user_id = ")
            .push_bind(actor_user_id.into_uuid());
    }
    if let Some(action) = filter.action.as_deref().filter(|s| !s.is_empty()) {
        qb.push(" AND action = ").push_bind(action);
    }
    if let Some(resource_type) = filter.resource_type.as_deref().filter(|s| !s.is_empty()) {
        qb.push(" AND resource_type = ").push_bind(resource_type);
    }
    if let Some(resource_id) = filter.resource_id.as_deref().filter(|s| !s.is_empty()) {
        qb.push(" AND resource_id = ").push_bind(resource_id);
    }

    qb.push(" ORDER BY created_at DESC LIMIT ")
        .push_bind(bounded_limit)
        .push(" OFFSET ")
        .push_bind(bounded_offset);

    let rows = qb.build_query_as::<AuditLogRow>().fetch_all(pool).await?;
    Ok(rows)
}
