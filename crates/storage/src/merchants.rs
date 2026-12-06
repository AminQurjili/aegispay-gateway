//! Merchant tenant repository.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::{PgExecutor, PgPool};
use time::OffsetDateTime;

use domain::ids::MerchantId;
use domain::money::Currency;

use crate::error::StorageError;

/// Lifecycle status of a merchant tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MerchantStatus {
    /// Active merchant permitted to process payments.
    Active,
    /// Suspended merchant blocked from new authorizations.
    Suspended,
    /// Merchant still completing onboarding checks.
    Onboarding,
}

impl MerchantStatus {
    /// Returns the canonical PostgreSQL enum string.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Suspended => "SUSPENDED",
            Self::Onboarding => "ONBOARDING",
        }
    }
}

impl FromStr for MerchantStatus {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ACTIVE" => Ok(Self::Active),
            "SUSPENDED" => Ok(Self::Suspended),
            "ONBOARDING" => Ok(Self::Onboarding),
            other => Err(StorageError::InvalidData(format!(
                "unsupported merchant_status: {other}"
            ))),
        }
    }
}

/// Persisted merchant tenant record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MerchantRow {
    /// Merchant ID.
    pub id: MerchantId,
    /// Display/legal merchant name.
    pub name: String,
    /// URL-safe unique slug.
    pub slug: String,
    /// Operational status.
    pub status: MerchantStatus,
    /// Default ISO 4217 settlement/checkout currency.
    pub default_currency: Currency,
    /// Variable fee in basis points (e.g. `250` = 2.50%).
    pub fee_bps: i32,
    /// Fixed per-transaction fee in minor units.
    pub fee_fixed_minor: i64,
    /// Whether cascading soft-decline failover to backup PoPs is enabled.
    pub auto_failover_enabled: bool,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Input parameters for creating a new merchant tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMerchant {
    /// Optional explicit merchant ID (generates a UUIDv7 if `None`).
    pub id: Option<MerchantId>,
    /// Display/legal merchant name.
    pub name: String,
    /// Unique URL-safe slug.
    pub slug: String,
    /// Initial operational status.
    pub status: MerchantStatus,
    /// Default ISO 4217 currency.
    pub default_currency: Currency,
    /// Variable fee in basis points (`>= 0`).
    pub fee_bps: i32,
    /// Fixed fee in minor units (`>= 0`).
    pub fee_fixed_minor: i64,
    /// Whether automatic PoP failover is enabled.
    pub auto_failover_enabled: bool,
}

/// Mutable configuration fields for updating an existing merchant.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateMerchantConfig {
    /// Optional updated variable fee in basis points (`>= 0`).
    pub fee_bps: Option<i32>,
    /// Optional updated fixed fee in minor units (`>= 0`).
    pub fee_fixed_minor: Option<i64>,
    /// Optional updated merchant status.
    pub status: Option<MerchantStatus>,
    /// Optional updated auto-failover flag.
    pub auto_failover_enabled: Option<bool>,
}

/// Fetches a single merchant by ID.
pub async fn get_merchant<'e>(
    executor: impl PgExecutor<'e>,
    id: MerchantId,
) -> Result<Option<MerchantRow>, StorageError> {
    let row = sqlx::query!(
        r#"
        SELECT
            id,
            name,
            slug,
            status::text AS "status!",
            default_currency::text AS "default_currency!",
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled,
            created_at,
            updated_at
        FROM merchants
        WHERE id = $1
        "#,
        id.into_uuid()
    )
    .fetch_optional(executor)
    .await?;

    row.map(|r| {
        Ok(MerchantRow {
            id: MerchantId::from_uuid(r.id),
            name: r.name,
            slug: r.slug,
            status: MerchantStatus::from_str(&r.status)?,
            default_currency: Currency::from_str(r.default_currency.trim())?,
            fee_bps: r.fee_bps,
            fee_fixed_minor: r.fee_fixed_minor,
            auto_failover_enabled: r.auto_failover_enabled,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    })
    .transpose()
}

/// Lists merchants ordered by creation timestamp descending.
pub async fn list_merchants(
    pool: &PgPool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MerchantRow>, StorageError> {
    let bounded_limit = limit.clamp(1, 200);
    let bounded_offset = offset.max(0);

    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            name,
            slug,
            status::text AS "status!",
            default_currency::text AS "default_currency!",
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled,
            created_at,
            updated_at
        FROM merchants
        ORDER BY created_at DESC
        LIMIT $1 OFFSET $2
        "#,
        bounded_limit,
        bounded_offset
    )
    .fetch_all(pool)
    .await?;

    let mut merchants = Vec::with_capacity(rows.len());
    for r in rows {
        merchants.push(MerchantRow {
            id: MerchantId::from_uuid(r.id),
            name: r.name,
            slug: r.slug,
            status: MerchantStatus::from_str(&r.status)?,
            default_currency: Currency::from_str(r.default_currency.trim())?,
            fee_bps: r.fee_bps,
            fee_fixed_minor: r.fee_fixed_minor,
            auto_failover_enabled: r.auto_failover_enabled,
            created_at: r.created_at,
            updated_at: r.updated_at,
        });
    }
    Ok(merchants)
}

/// Inserts a new merchant tenant record.
pub async fn create_merchant<'e>(
    executor: impl PgExecutor<'e>,
    params: &NewMerchant,
) -> Result<MerchantRow, StorageError> {
    let id = params.id.unwrap_or_default();
    let row = sqlx::query!(
        r#"
        INSERT INTO merchants (
            id,
            name,
            slug,
            status,
            default_currency,
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled
        )
        VALUES ($1, $2, $3, $4::text::merchant_status, $5, $6, $7, $8)
        RETURNING
            id,
            name,
            slug,
            status::text AS "status!",
            default_currency::text AS "default_currency!",
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled,
            created_at,
            updated_at
        "#,
        id.into_uuid(),
        &params.name,
        &params.slug,
        params.status.as_str(),
        params.default_currency.as_str(),
        params.fee_bps,
        params.fee_fixed_minor,
        params.auto_failover_enabled
    )
    .fetch_one(executor)
    .await?;

    Ok(MerchantRow {
        id: MerchantId::from_uuid(row.id),
        name: row.name,
        slug: row.slug,
        status: MerchantStatus::from_str(&row.status)?,
        default_currency: Currency::from_str(row.default_currency.trim())?,
        fee_bps: row.fee_bps,
        fee_fixed_minor: row.fee_fixed_minor,
        auto_failover_enabled: row.auto_failover_enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Updates merchant pricing, status, and failover configuration.
pub async fn update_merchant_config<'e>(
    executor: impl PgExecutor<'e>,
    id: MerchantId,
    config: &UpdateMerchantConfig,
) -> Result<MerchantRow, StorageError> {
    let status_str = config.status.map(|s| s.as_str());
    let row = sqlx::query!(
        r#"
        UPDATE merchants
        SET fee_bps = COALESCE($2, fee_bps),
            fee_fixed_minor = COALESCE($3, fee_fixed_minor),
            status = COALESCE($4::text::merchant_status, status),
            auto_failover_enabled = COALESCE($5, auto_failover_enabled),
            updated_at = now()
        WHERE id = $1
        RETURNING
            id,
            name,
            slug,
            status::text AS "status!",
            default_currency::text AS "default_currency!",
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled,
            created_at,
            updated_at
        "#,
        id.into_uuid(),
        config.fee_bps,
        config.fee_fixed_minor,
        status_str,
        config.auto_failover_enabled
    )
    .fetch_optional(executor)
    .await?
    .ok_or(StorageError::NotFound)?;

    Ok(MerchantRow {
        id: MerchantId::from_uuid(row.id),
        name: row.name,
        slug: row.slug,
        status: MerchantStatus::from_str(&row.status)?,
        default_currency: Currency::from_str(row.default_currency.trim())?,
        fee_bps: row.fee_bps,
        fee_fixed_minor: row.fee_fixed_minor,
        auto_failover_enabled: row.auto_failover_enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}
