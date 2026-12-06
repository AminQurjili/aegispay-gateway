//! Authentication endpoints (`/v1/auth/login`, `/v1/auth/logout`, `/v1/auth/me`).

use axum::{Json, extract::State};
use axum_extra::extract::CookieJar;
use storage::auth::find_user_by_email;
use storage::merchants::get_merchant;

use crate::AppState;
use crate::auth::{
    SessionUser, build_clear_session_cookie, build_session_cookie, sign_session_jwt,
    verify_password,
};
use crate::dto::{AuthUserDto, LoginRequest, LoginResponse, LogoutResponse};
use crate::errors::{ApiError, ApiJson};
use crate::middleware::ClientIp;

/// `POST /v1/auth/login` — verifies email/password with Argon2id and sets HttpOnly `aegis_session` cookie.
#[utoipa::path(
    post,
    path = "/v1/auth/login",
    tag = "Auth",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Authenticated session created", body = LoginResponse),
        (status = 401, description = "Invalid credentials", body = crate::errors::ProblemDetails),
        (status = 429, description = "Rate limit exceeded", body = crate::errors::ProblemDetails)
    )
)]
pub async fn login(
    State(state): State<AppState>,
    ClientIp(client_ip): ClientIp,
    jar: CookieJar,
    ApiJson { value: req, .. }: ApiJson<LoginRequest>,
) -> Result<(CookieJar, Json<LoginResponse>), ApiError> {
    state
        .rate_limiter
        .check(
            "auth_login",
            &client_ip,
            state.rate_limiter.config().auth_login,
        )
        .await?;

    let email = req.email.trim();
    if email.is_empty() || req.password.is_empty() {
        return Err(ApiError::unauthorized(
            "INVALID_CREDENTIALS",
            "Invalid email or password",
        ));
    }

    let user = find_user_by_email(&state.pool, email)
        .await?
        .ok_or_else(|| {
            ApiError::unauthorized("INVALID_CREDENTIALS", "Invalid email or password")
        })?;

    if !user.is_active {
        return Err(ApiError::unauthorized(
            "USER_DISABLED",
            "User account is disabled",
        ));
    }

    let password_ok = verify_password(&req.password, user.password_hash.expose())?;
    if !password_ok {
        return Err(ApiError::unauthorized(
            "INVALID_CREDENTIALS",
            "Invalid email or password",
        ));
    }

    let merchant_name = match user.merchant_id {
        Some(mid) => get_merchant(&state.pool, mid).await?.map(|m| m.name),
        None => None,
    };

    let token = sign_session_jwt(
        state.session_secret.expose(),
        user.id,
        &user.email,
        user.role,
        user.merchant_id,
    )?;

    let updated_jar = jar.add(build_session_cookie(token, state.cookie_secure));
    let user_uuid = user.id.into_uuid();
    let merchant_uuid = user.merchant_id.map(|m| m.into_uuid());
    let role_str = user.role.as_str().to_owned();

    let auth_user = AuthUserDto {
        user_id: user_uuid,
        id: user_uuid,
        email: user.email.clone(),
        role: role_str.clone(),
        merchant_id: merchant_uuid,
        merchant_name,
    };

    Ok((
        updated_jar,
        Json(LoginResponse {
            user_id: user_uuid,
            email: user.email,
            role: role_str,
            merchant_id: merchant_uuid,
            user: auth_user,
        }),
    ))
}

/// `POST /v1/auth/logout` — clears the `aegis_session` cookie.
#[utoipa::path(
    post,
    path = "/v1/auth/logout",
    tag = "Auth",
    responses(
        (status = 200, description = "Session cleared", body = LogoutResponse)
    )
)]
pub async fn logout(
    State(state): State<AppState>,
    jar: CookieJar,
) -> (CookieJar, Json<LogoutResponse>) {
    let updated_jar = jar.add(build_clear_session_cookie(state.cookie_secure));
    (updated_jar, Json(LogoutResponse { ok: true }))
}

/// `GET /v1/auth/me` — returns the currently authenticated user profile.
#[utoipa::path(
    get,
    path = "/v1/auth/me",
    tag = "Auth",
    responses(
        (status = 200, description = "Authenticated user profile", body = AuthUserDto),
        (status = 401, description = "Unauthenticated", body = crate::errors::ProblemDetails)
    )
)]
pub async fn me(
    State(state): State<AppState>,
    user: SessionUser,
) -> Result<Json<AuthUserDto>, ApiError> {
    let merchant_name = match user.merchant_id {
        Some(mid) => get_merchant(&state.pool, mid).await?.map(|m| m.name),
        None => None,
    };

    let user_uuid = user.user_id.into_uuid();
    Ok(Json(AuthUserDto {
        user_id: user_uuid,
        id: user_uuid,
        email: user.email,
        role: user.role.as_str().to_owned(),
        merchant_id: user.merchant_id.map(|m| m.into_uuid()),
        merchant_name,
    }))
}
