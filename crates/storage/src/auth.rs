//! API key authentication and RBAC user repositories.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgExecutor, PgPool};
use time::OffsetDateTime;

use domain::ids::{ApiKeyId, MerchantId, UserId};
use domain::secrets::Redacted;

use crate::error::StorageError;
use crate::merchants::MerchantStatus;

/// Role-Based Access Control role assigned to portal and back-office users.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UserRole {
    /// Merchant account owner with full tenant privileges.
    MerchantOwner,
    /// Merchant finance operator (refunds, exports, balances).
    MerchantFinance,
    /// Merchant developer (API keys, webhooks, sandbox).
    MerchantDev,
    /// Internal back-office read-only viewer.
    OpsViewer,
    /// Internal back-office risk & reconciliation operator.
    OpsRisk,
    /// Internal platform super administrator.
    SuperAdmin,
}

impl UserRole {
    /// Returns the canonical PostgreSQL `user_role` enum string.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::MerchantOwner => "MERCHANT_OWNER",
            Self::MerchantFinance => "MERCHANT_FINANCE",
            Self::MerchantDev => "MERCHANT_DEV",
            Self::OpsViewer => "OPS_VIEWER",
            Self::OpsRisk => "OPS_RISK",
            Self::SuperAdmin => "SUPER_ADMIN",
        }
    }

    /// Returns `true` if this role belongs to the internal Back Office.
    #[must_use]
    pub const fn is_admin_role(&self) -> bool {
        matches!(self, Self::OpsViewer | Self::OpsRisk | Self::SuperAdmin)
    }

    /// Returns `true` if this role belongs to a merchant portal tenant.
    #[must_use]
    pub const fn is_merchant_role(&self) -> bool {
        matches!(
            self,
            Self::MerchantOwner | Self::MerchantFinance | Self::MerchantDev
        )
    }
}

impl FromStr for UserRole {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "MERCHANT_OWNER" => Ok(Self::MerchantOwner),
            "MERCHANT_FINANCE" => Ok(Self::MerchantFinance),
            "MERCHANT_DEV" => Ok(Self::MerchantDev),
            "OPS_VIEWER" => Ok(Self::OpsViewer),
            "OPS_RISK" => Ok(Self::OpsRisk),
            "SUPER_ADMIN" => Ok(Self::SuperAdmin),
            other => Err(StorageError::InvalidData(format!(
                "unsupported user_role: {other}"
            ))),
        }
    }
}

/// Authenticated merchant API key principal resolved from `Authorization: Bearer ...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeyPrincipal {
    /// Authenticated API key ID.
    pub api_key_id: ApiKeyId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Current status of the owning merchant.
    pub merchant_status: MerchantStatus,
    /// Granted API key scopes.
    pub scopes: Vec<String>,
}

/// Persisted API key metadata (never contains the raw key or SHA-256 hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeyRow {
    /// API key ID.
    pub id: ApiKeyId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Human-readable label.
    pub name: String,
    /// Masked display prefix (e.g. `sk_test_acme_dev_`).
    pub key_prefix: String,
    /// Granted permission scopes.
    pub scopes: Vec<String>,
    /// Revocation timestamp if revoked.
    pub revoked_at: Option<OffsetDateTime>,
    /// Last authenticated usage timestamp.
    pub last_used_at: Option<OffsetDateTime>,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
}

/// Parameters for creating a new merchant API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewApiKey {
    /// Optional explicit API key ID (generates UUIDv7 if `None`).
    pub id: Option<ApiKeyId>,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Human-readable key label.
    pub name: String,
    /// Safe display prefix (`sk_test_...`).
    pub key_prefix: String,
    /// SHA-256 digest of the raw API key, wrapped in [`Redacted`].
    pub key_hash: Redacted<Vec<u8>>,
    /// Granted permission scopes.
    pub scopes: Vec<String>,
}

/// Persisted portal or back-office user record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    /// User ID.
    pub id: UserId,
    /// Owning merchant tenant ID (`None` for internal back-office admins).
    pub merchant_id: Option<MerchantId>,
    /// Unique login email.
    pub email: String,
    /// Argon2id password hash wrapped in [`Redacted`].
    pub password_hash: Redacted<String>,
    /// Assigned RBAC role.
    pub role: UserRole,
    /// Whether the account is active.
    pub is_active: bool,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
}

/// Parameters for creating a new RBAC user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUser {
    /// Optional explicit user ID (generates UUIDv7 if `None`).
    pub id: Option<UserId>,
    /// Owning merchant tenant ID (`None` for back-office roles).
    pub merchant_id: Option<MerchantId>,
    /// Unique email address.
    pub email: String,
    /// Argon2id password hash wrapped in [`Redacted`].
    pub password_hash: Redacted<String>,
    /// Assigned RBAC role.
    pub role: UserRole,
    /// Initial active flag.
    pub is_active: bool,
}

/// Computes the SHA-256 digest of a raw secret (`sk_test_...` or `client_secret`) for storage/lookup.
#[must_use]
pub fn sha256_bytes(raw_secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(raw_secret);
    hasher.finalize().into()
}

/// Looks up an active (non-revoked) API key by its SHA-256 digest and updates `last_used_at`.
pub async fn lookup_api_key_by_hash(
    pool: &PgPool,
    sha256_digest: &[u8],
) -> Result<Option<ApiKeyPrincipal>, StorageError> {
    let row = sqlx::query!(
        r#"
        UPDATE api_keys ak
        SET last_used_at = now()
        FROM merchants m
        WHERE ak.merchant_id = m.id
          AND ak.key_hash = $1
          AND ak.revoked_at IS NULL
        RETURNING
            ak.id AS api_key_id,
            ak.merchant_id,
            m.status::text AS "merchant_status!",
            ak.scopes
        "#,
        sha256_digest
    )
    .fetch_optional(pool)
    .await?;

    row.map(|r| {
        Ok(ApiKeyPrincipal {
            api_key_id: ApiKeyId::from_uuid(r.api_key_id),
            merchant_id: MerchantId::from_uuid(r.merchant_id),
            merchant_status: MerchantStatus::from_str(&r.merchant_status)?,
            scopes: r.scopes,
        })
    })
    .transpose()
}

/// Inserts a new API key record and returns its redacted metadata row.
pub async fn create_api_key<'e>(
    executor: impl PgExecutor<'e>,
    params: &NewApiKey,
) -> Result<ApiKeyRow, StorageError> {
    let id = params.id.unwrap_or_default();
    let row = sqlx::query!(
        r#"
        INSERT INTO api_keys (
            id,
            merchant_id,
            name,
            key_prefix,
            key_hash,
            scopes
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING
            id,
            merchant_id,
            name,
            key_prefix,
            scopes,
            revoked_at,
            last_used_at,
            created_at
        "#,
        id.into_uuid(),
        params.merchant_id.into_uuid(),
        &params.name,
        &params.key_prefix,
        params.key_hash.expose().as_slice(),
        &params.scopes
    )
    .fetch_one(executor)
    .await?;

    Ok(ApiKeyRow {
        id: ApiKeyId::from_uuid(row.id),
        merchant_id: MerchantId::from_uuid(row.merchant_id),
        name: row.name,
        key_prefix: row.key_prefix,
        scopes: row.scopes,
        revoked_at: row.revoked_at,
        last_used_at: row.last_used_at,
        created_at: row.created_at,
    })
}

/// Lists all API keys belonging to `merchant_id`.
pub async fn list_api_keys_for_merchant<'e>(
    executor: impl PgExecutor<'e>,
    merchant_id: MerchantId,
) -> Result<Vec<ApiKeyRow>, StorageError> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            merchant_id,
            name,
            key_prefix,
            scopes,
            revoked_at,
            last_used_at,
            created_at
        FROM api_keys
        WHERE merchant_id = $1
        ORDER BY created_at DESC
        "#,
        merchant_id.into_uuid()
    )
    .fetch_all(executor)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ApiKeyRow {
            id: ApiKeyId::from_uuid(r.id),
            merchant_id: MerchantId::from_uuid(r.merchant_id),
            name: r.name,
            key_prefix: r.key_prefix,
            scopes: r.scopes,
            revoked_at: r.revoked_at,
            last_used_at: r.last_used_at,
            created_at: r.created_at,
        })
        .collect())
}

/// Revokes an active API key strictly scoped to `merchant_id` (anti-IDOR).
pub async fn revoke_api_key<'e>(
    executor: impl PgExecutor<'e>,
    merchant_id: MerchantId,
    api_key_id: ApiKeyId,
) -> Result<(), StorageError> {
    let result = sqlx::query!(
        r#"
        UPDATE api_keys
        SET revoked_at = now()
        WHERE id = $1
          AND merchant_id = $2
          AND revoked_at IS NULL
        "#,
        api_key_id.into_uuid(),
        merchant_id.into_uuid()
    )
    .execute(executor)
    .await?;

    if result.rows_affected() == 0 {
        return Err(StorageError::NotFound);
    }
    Ok(())
}

/// Finds a portal or back-office user by email (case-sensitive exact match).
pub async fn find_user_by_email<'e>(
    executor: impl PgExecutor<'e>,
    email: &str,
) -> Result<Option<UserRow>, StorageError> {
    let row = sqlx::query!(
        r#"
        SELECT
            id,
            merchant_id,
            email,
            password_hash,
            role::text AS "role!",
            is_active,
            created_at,
            updated_at
        FROM users
        WHERE email = $1
        "#,
        email
    )
    .fetch_optional(executor)
    .await?;

    row.map(|r| {
        Ok(UserRow {
            id: UserId::from_uuid(r.id),
            merchant_id: r.merchant_id.map(MerchantId::from_uuid),
            email: r.email,
            password_hash: Redacted::new(r.password_hash),
            role: UserRole::from_str(&r.role)?,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    })
    .transpose()
}

/// Finds a portal or back-office user by ID.
pub async fn find_user_by_id<'e>(
    executor: impl PgExecutor<'e>,
    id: UserId,
) -> Result<Option<UserRow>, StorageError> {
    let row = sqlx::query!(
        r#"
        SELECT
            id,
            merchant_id,
            email,
            password_hash,
            role::text AS "role!",
            is_active,
            created_at,
            updated_at
        FROM users
        WHERE id = $1
        "#,
        id.into_uuid()
    )
    .fetch_optional(executor)
    .await?;

    row.map(|r| {
        Ok(UserRow {
            id: UserId::from_uuid(r.id),
            merchant_id: r.merchant_id.map(MerchantId::from_uuid),
            email: r.email,
            password_hash: Redacted::new(r.password_hash),
            role: UserRole::from_str(&r.role)?,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    })
    .transpose()
}

/// Inserts a new RBAC user record.
pub async fn create_user<'e>(
    executor: impl PgExecutor<'e>,
    params: &NewUser,
) -> Result<UserRow, StorageError> {
    let id = params.id.unwrap_or_default();
    let merchant_uuid = params.merchant_id.map(MerchantId::into_uuid);

    let row = sqlx::query!(
        r#"
        INSERT INTO users (
            id,
            merchant_id,
            email,
            password_hash,
            role,
            is_active
        )
        VALUES ($1, $2, $3, $4, $5::text::user_role, $6)
        RETURNING
            id,
            merchant_id,
            email,
            password_hash,
            role::text AS "role!",
            is_active,
            created_at,
            updated_at
        "#,
        id.into_uuid(),
        merchant_uuid,
        &params.email,
        params.password_hash.expose(),
        params.role.as_str(),
        params.is_active
    )
    .fetch_one(executor)
    .await?;

    Ok(UserRow {
        id: UserId::from_uuid(row.id),
        merchant_id: row.merchant_id.map(MerchantId::from_uuid),
        email: row.email,
        password_hash: Redacted::new(row.password_hash),
        role: UserRole::from_str(&row.role)?,
        is_active: row.is_active,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}
