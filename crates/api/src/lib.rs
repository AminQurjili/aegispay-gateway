//! AegisPay Core REST API: Axum 0.8 server, Auth/RBAC, OpenAPI 3.1, rate limiting, and Prometheus telemetry.

use std::sync::Arc;
use std::time::Duration;

use axum::{Router, extract::DefaultBodyLimit, http::StatusCode};
use connector_kit::build_default_hardened_http_client;
use domain::ids::MerchantId;
use domain::secrets::Redacted;
use metrics_exporter_prometheus::PrometheusHandle;
use redis::aio::ConnectionManager;
use routing::{CircuitBreakerRegistry, PaymentService, PoPRouter};
use sqlx::PgPool;
use tower_http::{
    request_id::{PropagateRequestIdLayer, SetRequestIdLayer},
    timeout::TimeoutLayer,
};
use url::Url;
use uuid::Uuid;

pub mod auth;
pub mod dto;
pub mod errors;
pub mod idempotency;
pub mod metrics;
pub mod middleware;
pub mod routes;

use crate::middleware::{RateLimitConfig, RateLimiter};

/// Maximum allowed HTTP request body size (`64 KiB`).
pub const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024;

/// Seeded Demo Merchant UUID (`Acme Global Commerce`).
pub const DEFAULT_DEMO_MERCHANT_ID: MerchantId =
    MerchantId::from_uuid(Uuid::from_u128(0x1111_1111_1111_7111_8111_1111_1111_1111));

/// Runtime configuration for the AegisPay API server.
#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// Port to bind (`API_PORT`, default `8080`).
    pub port: u16,
    /// Allowed browser origin(s) for CORS (`WEB_ORIGIN`, default `http://localhost:3000`).
    pub web_origin: String,
    /// Signing secret for `aegis_session` HS256 JWTs (`SESSION_SIGNING_SECRET`).
    pub session_signing_secret: Redacted<String>,
    /// Whether `Secure` flag is set on `aegis_session` cookie (`COOKIE_SECURE`, default `false`).
    pub cookie_secure: bool,
    /// Base URL for `vault-proxy` (`/healthz` readiness checks).
    pub vault_proxy_url: Url,
    /// Base URL for `pop-simulator` (`/healthz` and `/sim/v1/admin/fault-injection`).
    pub pop_sim_url: Url,
    /// Seeded Demo Merchant ID for `/v1/public/sandbox/checkout`.
    pub demo_merchant_id: MerchantId,
    /// Sliding-window rate limiter thresholds.
    pub rate_limits: RateLimitConfig,
}

impl ApiConfig {
    /// Loads [`ApiConfig`] from environment variables using local dev defaults where appropriate.
    pub fn from_env() -> Result<Self, String> {
        let port = std::env::var("API_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(8080);

        let web_origin =
            std::env::var("WEB_ORIGIN").unwrap_or_else(|_| "http://localhost:3000".to_owned());

        let session_signing_secret = std::env::var("SESSION_SIGNING_SECRET")
            .map_err(|_| "SESSION_SIGNING_SECRET environment variable is required".to_owned())?;
        if session_signing_secret.len() < 32 {
            return Err("SESSION_SIGNING_SECRET must be at least 32 characters long".to_owned());
        }

        let cookie_secure = std::env::var("COOKIE_SECURE")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
            .unwrap_or(false);

        let vault_raw =
            std::env::var("VAULT_PROXY_URL").unwrap_or_else(|_| "http://localhost:8081".to_owned());
        let vault_proxy_url = Url::parse(vault_raw.trim())
            .map_err(|err| format!("invalid VAULT_PROXY_URL: {err}"))?;

        let pop_raw =
            std::env::var("POP_SIM_URL").unwrap_or_else(|_| "http://localhost:8090".to_owned());
        let pop_sim_url =
            Url::parse(pop_raw.trim()).map_err(|err| format!("invalid POP_SIM_URL: {err}"))?;

        let mut rate_limits = RateLimitConfig::default();
        if let Some(v) = parse_u32_env("RATE_LIMIT_M2M_PER_SEC") {
            rate_limits.merchant_m2m.max_requests = v;
        }
        if let Some(v) = parse_u32_env("RATE_LIMIT_CHECKOUT_CONFIRM_PER_MIN") {
            rate_limits.checkout_confirm.max_requests = v;
        }
        if let Some(v) = parse_u32_env("RATE_LIMIT_AUTH_LOGIN_PER_MIN") {
            rate_limits.auth_login.max_requests = v;
        }
        if let Some(v) = parse_u32_env("RATE_LIMIT_SANDBOX_CHECKOUT_PER_MIN") {
            rate_limits.sandbox_checkout.max_requests = v;
        }

        Ok(Self {
            port,
            web_origin,
            session_signing_secret: Redacted::new(session_signing_secret),
            cookie_secure,
            vault_proxy_url,
            pop_sim_url,
            demo_merchant_id: DEFAULT_DEMO_MERCHANT_ID,
            rate_limits,
        })
    }
}

fn parse_u32_env(name: &str) -> Option<u32> {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
}

/// Shared application state injected into Axum handlers and middleware.
#[derive(Clone)]
pub struct AppState {
    /// Bounded PostgreSQL connection pool.
    pub pool: PgPool,
    /// Two-phase payment orchestrator.
    pub payment_service: PaymentService,
    /// Rules-based PoP router.
    pub router: PoPRouter,
    /// Valkey-backed (with in-memory fallback) circuit breaker registry.
    pub circuit_breakers: Arc<CircuitBreakerRegistry>,
    /// Valkey-backed (with in-memory fallback) sliding-window rate limiter.
    pub rate_limiter: Arc<RateLimiter>,
    /// Optional Valkey connection manager for readiness pings.
    pub valkey: Option<ConnectionManager>,
    /// HS256 JWT signing secret for portal/admin session cookies.
    pub session_secret: Redacted<String>,
    /// Cookie `Secure` attribute toggle.
    pub cookie_secure: bool,
    /// Configured `WEB_ORIGIN`.
    pub web_origin: String,
    /// Vault Proxy base URL.
    pub vault_proxy_url: Url,
    /// PoP Simulator base URL.
    pub pop_sim_url: Url,
    /// Hardened outbound HTTP client (3s connect, 12s request timeout, zero redirects).
    pub http_client: reqwest::Client,
    /// Prometheus exposition handle.
    pub metrics_handle: PrometheusHandle,
    /// Demo Merchant ID used by `/v1/public/sandbox/checkout`.
    pub demo_merchant_id: MerchantId,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("web_origin", &self.web_origin)
            .field("cookie_secure", &self.cookie_secure)
            .field("vault_proxy_url", &self.vault_proxy_url.as_str())
            .field("pop_sim_url", &self.pop_sim_url.as_str())
            .field("demo_merchant_id", &self.demo_merchant_id)
            .field("session_secret", &"[REDACTED]")
            .finish()
    }
}

impl AppState {
    /// Constructs a new [`AppState`] from dependencies and [`ApiConfig`].
    pub fn new(
        pool: PgPool,
        router: PoPRouter,
        circuit_breakers: Arc<CircuitBreakerRegistry>,
        valkey: Option<ConnectionManager>,
        config: &ApiConfig,
        metrics_handle: PrometheusHandle,
    ) -> Result<Self, String> {
        let payment_service = PaymentService::new(pool.clone(), router.clone());
        let rate_limiter = Arc::new(RateLimiter::new(valkey.clone(), config.rate_limits.clone()));
        let http_client = build_default_hardened_http_client()
            .map_err(|err| format!("failed to build hardened HTTP client: {err}"))?;

        Ok(Self {
            pool,
            payment_service,
            router,
            circuit_breakers,
            rate_limiter,
            valkey,
            session_secret: config.session_signing_secret.clone(),
            cookie_secure: config.cookie_secure,
            web_origin: config.web_origin.clone(),
            vault_proxy_url: config.vault_proxy_url.clone(),
            pop_sim_url: config.pop_sim_url.clone(),
            http_client,
            metrics_handle,
            demo_merchant_id: config.demo_merchant_id,
        })
    }
}

/// Builds the complete production-hardened Axum [`Router`] with middleware stack and OpenAPI 3.1 routes.
pub fn build_router(state: AppState) -> Router {
    let web_origin = state.web_origin.clone();

    routes::api_routes()
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::metrics_and_problem_enrichment,
        ))
        .layer(middleware::build_cors_layer(&web_origin))
        .layer(PropagateRequestIdLayer::new(middleware::REQUEST_ID_HEADER))
        .layer(middleware::sensitive_response_headers_layer())
        .layer(middleware::build_trace_layer())
        .layer(middleware::sensitive_request_headers_layer())
        .layer(SetRequestIdLayer::new(
            middleware::REQUEST_ID_HEADER,
            middleware::MakeUuidV7RequestId,
        ))
        .with_state(state)
}

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "api"
}
