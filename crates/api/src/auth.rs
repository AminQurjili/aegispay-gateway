//! Authentication, Argon2id password hashing, JWT session cookies, and RBAC extractors.

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{HeaderMap, header, request::Parts},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use domain::ids::{ApiKeyId, MerchantId, UserId};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use storage::auth::{UserRole, find_user_by_id, lookup_api_key_by_hash, sha256_bytes};
use storage::merchants::MerchantStatus;
use storage::payments::PaymentIntentRow;
use subtle::ConstantTimeEq;

use crate::AppState;
use crate::errors::ApiError;
use crate::middleware::{extract_client_ip, extract_user_agent};

/// Cookie name used to store the signed HttpOnly portal/admin session JWT.
pub const SESSION_COOKIE_NAME: &str = "aegis_session";

/// Session lifetime in seconds (12 hours).
pub const SESSION_TTL_SECS: u64 = 12 * 3600;

/// JWT claims encoded inside the `aegis_session` cookie.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionClaims {
    /// Subject user UUID.
    pub sub: String,
    /// User email address.
    pub email: String,
    /// Canonical RBAC role.
    pub role: UserRole,
    /// Owning merchant ID for merchant portal users (`None` for back-office admins).
    pub merchant_id: Option<String>,
    /// Issued-at UNIX timestamp (seconds).
    pub iat: u64,
    /// Expiration UNIX timestamp (seconds).
    pub exp: u64,
}

/// Hashes a plaintext password using Argon2id with a CSPRNG salt.
pub fn hash_password(password: &str) -> Result<String, ApiError> {
    if password.len() < 8 || password.len() > 256 {
        return Err(ApiError::unprocessable(
            "INVALID_PASSWORD",
            "Password must be between 8 and 256 characters",
        ));
    }
    let argon2 = Argon2::default();
    let hash = argon2.hash_password(password.as_bytes()).map_err(|err| {
        tracing::error!(error = %err, "argon2id password hashing failed");
        ApiError::internal("Failed to process password")
    })?;
    Ok(hash.to_string())
}

/// Verifies a plaintext password against a stored Argon2id PHC hash string.
pub fn verify_password(password: &str, stored_hash: &str) -> Result<bool, ApiError> {
    let parsed = PasswordHash::new(stored_hash).map_err(|err| {
        tracing::error!(error = %err, "stored password hash is malformed");
        ApiError::internal("Authentication verification failed")
    })?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

/// Signs a session JWT (`HS256`) for `user`.
pub fn sign_session_jwt(
    secret: &str,
    user_id: UserId,
    email: &str,
    role: UserRole,
    merchant_id: Option<MerchantId>,
) -> Result<String, ApiError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let claims = SessionClaims {
        sub: user_id.to_string(),
        email: email.to_owned(),
        role,
        merchant_id: merchant_id.map(|id| id.to_string()),
        iat: now,
        exp: now.saturating_add(SESSION_TTL_SECS),
    };

    let key = EncodingKey::from_secret(secret.as_bytes()).map_err(|err| {
        tracing::error!(error = %err, "failed to construct JWT encoding key");
        ApiError::internal("Failed to issue session token")
    })?;

    encode(&Header::new(Algorithm::HS256), &claims, &key).map_err(|err| {
        tracing::error!(error = %err, "failed to sign session JWT");
        ApiError::internal("Failed to issue session token")
    })
}

/// Decodes and validates an `HS256` session JWT.
pub fn verify_session_jwt(secret: &str, token: &str) -> Result<SessionClaims, ApiError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_exp = true;

    let key = DecodingKey::from_secret(secret.as_bytes()).map_err(|_| {
        ApiError::unauthorized("INVALID_SESSION", "Session token is invalid or expired")
    })?;

    let token_data = decode::<SessionClaims>(token, &key, &validation).map_err(|_| {
        ApiError::unauthorized("INVALID_SESSION", "Session token is invalid or expired")
    })?;

    Ok(token_data.claims)
}

/// Builds the `Set-Cookie` value for an authenticated `aegis_session`.
#[must_use]
pub fn build_session_cookie(token: String, cookie_secure: bool) -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE_NAME, token))
        .path("/")
        .http_only(true)
        .secure(cookie_secure)
        .same_site(SameSite::Lax)
        .max_age(time::Duration::seconds(
            i64::try_from(SESSION_TTL_SECS).unwrap_or(43_200),
        ))
        .build()
}

/// Builds an expired `aegis_session` cookie to clear the browser session on logout.
#[must_use]
pub fn build_clear_session_cookie(cookie_secure: bool) -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE_NAME, ""))
        .path("/")
        .http_only(true)
        .secure(cookie_secure)
        .same_site(SameSite::Lax)
        .max_age(time::Duration::ZERO)
        .build()
}

/// Constant-time verification of a hosted-checkout `client_secret` against `PaymentIntentRow`.
pub fn verify_checkout_secret(row: &PaymentIntentRow, raw_secret: &str) -> Result<(), ApiError> {
    let Some(stored_hash) = row.client_secret_hash.as_ref() else {
        return Err(ApiError::unauthorized(
            "INVALID_CLIENT_SECRET",
            "Invalid checkout client_secret",
        ));
    };
    let candidate_hash = sha256_bytes(raw_secret.as_bytes());
    let matches = stored_hash.expose().as_slice().ct_eq(&candidate_hash);
    if !bool::from(matches) {
        return Err(ApiError::unauthorized(
            "INVALID_CLIENT_SECRET",
            "Invalid checkout client_secret",
        ));
    }
    Ok(())
}

/// Authenticated merchant API principal extracted from `Authorization: Bearer sk_test_...`.
#[derive(Debug, Clone)]
pub struct MerchantApiAuth {
    /// Authenticated API key ID.
    pub api_key_id: ApiKeyId,
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Granted scopes on the API key.
    pub scopes: Vec<String>,
}

/// Parses a bearer token from an `Authorization` header if present.
#[must_use]
pub fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    if let Some(rest) = raw.strip_prefix("Bearer ") {
        let tok = rest.trim();
        if !tok.is_empty() {
            return Some(tok);
        }
    } else if let Some(rest) = raw.strip_prefix("bearer ") {
        let tok = rest.trim();
        if !tok.is_empty() {
            return Some(tok);
        }
    }
    None
}

/// Authenticates a bearer API key against PostgreSQL and enforces tenant status + rate limits.
pub async fn authenticate_api_key(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<MerchantApiAuth, ApiError> {
    let token = extract_bearer_token(headers).ok_or_else(|| {
        ApiError::unauthorized(
            "MISSING_API_KEY",
            "Authorization: Bearer <api_key> header is required",
        )
    })?;

    let digest = sha256_bytes(token.as_bytes());
    let principal = lookup_api_key_by_hash(&state.pool, &digest)
        .await?
        .ok_or_else(|| {
            ApiError::unauthorized("INVALID_API_KEY", "API key is invalid or has been revoked")
        })?;

    match principal.merchant_status {
        MerchantStatus::Active => {}
        MerchantStatus::Suspended => {
            return Err(ApiError::forbidden(
                "MERCHANT_SUSPENDED",
                "Merchant account is suspended",
            ));
        }
        MerchantStatus::Onboarding => {
            return Err(ApiError::forbidden(
                "MERCHANT_NOT_ACTIVE",
                "Merchant account has not completed onboarding",
            ));
        }
    }

    state
        .rate_limiter
        .check(
            "merchant_m2m",
            &principal.merchant_id.to_string(),
            state.rate_limiter.config().merchant_m2m,
        )
        .await?;

    Ok(MerchantApiAuth {
        api_key_id: principal.api_key_id,
        merchant_id: principal.merchant_id,
        scopes: principal.scopes,
    })
}

impl FromRequestParts<AppState> for MerchantApiAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        authenticate_api_key(state, &parts.headers).await
    }
}

/// Authenticated portal or back-office user extracted from the `aegis_session` cookie.
#[derive(Debug, Clone)]
pub struct SessionUser {
    /// Authenticated user ID.
    pub user_id: UserId,
    /// User email address.
    pub email: String,
    /// Assigned RBAC role.
    pub role: UserRole,
    /// Owning merchant tenant ID (`None` for back-office admins).
    pub merchant_id: Option<MerchantId>,
    /// Client IP address (for audit logging).
    pub actor_ip: String,
    /// Client User-Agent (for audit logging).
    pub actor_user_agent: Option<String>,
}

impl FromRequestParts<AppState> for SessionUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let cookie = jar.get(SESSION_COOKIE_NAME).ok_or_else(|| {
            ApiError::unauthorized(
                "UNAUTHENTICATED",
                "Authentication session cookie is required",
            )
        })?;

        let claims = verify_session_jwt(state.session_secret.expose(), cookie.value())?;
        let user_id: UserId = claims.sub.parse().map_err(|_| {
            ApiError::unauthorized("INVALID_SESSION", "Session token subject is invalid")
        })?;

        let user_row = find_user_by_id(&state.pool, user_id)
            .await?
            .ok_or_else(|| {
                ApiError::unauthorized("INVALID_SESSION", "User account no longer exists")
            })?;

        if !user_row.is_active {
            return Err(ApiError::unauthorized(
                "USER_DISABLED",
                "User account is disabled",
            ));
        }

        let connect_addr = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0);

        Ok(Self {
            user_id: user_row.id,
            email: user_row.email,
            role: user_row.role,
            merchant_id: user_row.merchant_id,
            actor_ip: extract_client_ip(&parts.headers, connect_addr),
            actor_user_agent: extract_user_agent(&parts.headers),
        })
    }
}

/// RBAC guard permitting only Merchant Portal roles (`MERCHANT_OWNER`, `MERCHANT_FINANCE`, `MERCHANT_DEV`)
/// bound to a non-null `merchant_id`.
#[derive(Debug, Clone)]
pub struct RequireMerchantRole {
    /// Underlying authenticated session user.
    pub user: SessionUser,
    /// Guaranteed non-null tenant merchant ID.
    pub merchant_id: MerchantId,
}

impl FromRequestParts<AppState> for RequireMerchantRole {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = SessionUser::from_request_parts(parts, state).await?;
        if !user.role.is_merchant_role() {
            return Err(ApiError::forbidden(
                "FORBIDDEN_ROLE",
                "Merchant portal role is required for this endpoint",
            ));
        }
        let merchant_id = user.merchant_id.ok_or_else(|| {
            ApiError::forbidden(
                "FORBIDDEN_TENANT_MISSING",
                "Merchant portal user is not bound to a merchant tenant",
            )
        })?;
        Ok(Self { user, merchant_id })
    }
}

/// RBAC guard permitting internal Back Office roles (`OPS_VIEWER`, `OPS_RISK`, `SUPER_ADMIN`).
#[derive(Debug, Clone)]
pub struct RequireAdminRole(pub SessionUser);

impl FromRequestParts<AppState> for RequireAdminRole {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = SessionUser::from_request_parts(parts, state).await?;
        if !user.role.is_admin_role() {
            return Err(ApiError::forbidden(
                "FORBIDDEN_ADMIN_REQUIRED",
                "Back Office administrator role is required for this endpoint",
            ));
        }
        Ok(Self(user))
    }
}

/// RBAC guard permitting mutating Back Office operations (`OPS_RISK`, `SUPER_ADMIN`).
#[derive(Debug, Clone)]
pub struct RequireAdminWriteRole(pub SessionUser);

impl FromRequestParts<AppState> for RequireAdminWriteRole {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = SessionUser::from_request_parts(parts, state).await?;
        if !matches!(user.role, UserRole::OpsRisk | UserRole::SuperAdmin) {
            return Err(ApiError::forbidden(
                "FORBIDDEN_ADMIN_WRITE_REQUIRED",
                "Back Office write role (OPS_RISK or SUPER_ADMIN) is required",
            ));
        }
        Ok(Self(user))
    }
}
