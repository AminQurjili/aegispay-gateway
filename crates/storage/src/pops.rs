//! Point-of-Presence (PoP) connector routing configuration repository.

use serde::{Deserialize, Serialize};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use domain::money::Currency;

use crate::error::StorageError;

/// Persisted upstream PoP connector routing and cost configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopConfigRow {
    /// Surrogate row UUID.
    pub id: Uuid,
    /// Stable connector identifier (e.g. `pop_sim_primary`).
    pub provider_id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Ascending routing priority (`1` = highest priority).
    pub priority: i32,
    /// Supported ISO 4217 3-letter currency codes.
    pub supported_currencies: Vec<String>,
    /// Whether this PoP is active for routing.
    pub enabled: bool,
    /// Upstream processor cost in basis points (`>= 0`).
    pub cost_bps: i32,
    /// Upstream processor fixed cost in minor units (`>= 0`).
    pub cost_fixed_minor: i64,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Mutable fields for updating a PoP configuration from Back Office Admin.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdatePopConfig {
    /// Optional updated priority (`> 0`).
    pub priority: Option<i32>,
    /// Optional updated enabled flag.
    pub enabled: Option<bool>,
    /// Optional updated cost in basis points (`>= 0`).
    pub cost_bps: Option<i32>,
    /// Optional updated fixed cost in minor units (`>= 0`).
    pub cost_fixed_minor: Option<i64>,
    /// Optional updated list of supported ISO 4217 currency codes.
    pub supported_currencies: Option<Vec<String>>,
}

/// Lists all enabled PoP configs supporting `currency`, ordered by ascending `priority`.
pub async fn list_enabled_pops_for_currency<'e>(
    executor: impl PgExecutor<'e>,
    currency: Currency,
) -> Result<Vec<PopConfigRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            provider_id,
            display_name,
            priority,
            supported_currencies,
            enabled,
            cost_bps,
            cost_fixed_minor,
            updated_at
        FROM pop_configs
        WHERE enabled = TRUE
          AND $1 = ANY(supported_currencies)
        ORDER BY priority ASC, provider_id ASC
        "#,
        currency.as_str()
    )
    .fetch_all(executor)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| PopConfigRow {
            id: r.id,
            provider_id: r.provider_id,
            display_name: r.display_name,
            priority: r.priority,
            supported_currencies: r.supported_currencies,
            enabled: r.enabled,
            cost_bps: r.cost_bps,
            cost_fixed_minor: r.cost_fixed_minor,
            updated_at: r.updated_at,
        })
        .collect())
}

/// Lists all PoP configs regardless of enabled status, ordered by ascending `priority`.
pub async fn list_all_pops<'e>(
    executor: impl PgExecutor<'e>,
) -> Result<Vec<PopConfigRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            provider_id,
            display_name,
            priority,
            supported_currencies,
            enabled,
            cost_bps,
            cost_fixed_minor,
            updated_at
        FROM pop_configs
        ORDER BY priority ASC, provider_id ASC
        "#
    )
    .fetch_all(executor)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| PopConfigRow {
            id: r.id,
            provider_id: r.provider_id,
            display_name: r.display_name,
            priority: r.priority,
            supported_currencies: r.supported_currencies,
            enabled: r.enabled,
            cost_bps: r.cost_bps,
            cost_fixed_minor: r.cost_fixed_minor,
            updated_at: r.updated_at,
        })
        .collect())
}

/// Updates routing priority, enabled status, and cost settings for a PoP provider.
pub async fn update_pop_config<'e>(
    executor: impl PgExecutor<'e>,
    provider_id: &str,
    update: &UpdatePopConfig,
) -> Result<PopConfigRow, StorageError> {
    let row = sqlx::query!(
        r#"
        UPDATE pop_configs
        SET priority = COALESCE($2, priority),
            enabled = COALESCE($3, enabled),
            cost_bps = COALESCE($4, cost_bps),
            cost_fixed_minor = COALESCE($5, cost_fixed_minor),
            supported_currencies = COALESCE($6, supported_currencies),
            updated_at = now()
        WHERE provider_id = $1
        RETURNING
            id,
            provider_id,
            display_name,
            priority,
            supported_currencies,
            enabled,
            cost_bps,
            cost_fixed_minor,
            updated_at
        "#,
        provider_id,
        update.priority,
        update.enabled,
        update.cost_bps,
        update.cost_fixed_minor,
        update.supported_currencies.as_deref()
    )
    .fetch_optional(executor)
    .await?
    .ok_or(StorageError::NotFound)?;

    Ok(PopConfigRow {
        id: row.id,
        provider_id: row.provider_id,
        display_name: row.display_name,
        priority: row.priority,
        supported_currencies: row.supported_currencies,
        enabled: row.enabled,
        cost_bps: row.cost_bps,
        cost_fixed_minor: row.cost_fixed_minor,
        updated_at: row.updated_at,
    })
}
