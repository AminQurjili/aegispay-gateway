//! HTTP middleware stack: UUIDv7 Request IDs, PII-safe tracing, CORS, Valkey rate limiting, and RFC 9457 enrichment.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::{
    body::{Body, to_bytes},
    extract::{ConnectInfo, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use connector_kit::redact_pan_tokens;
use redis::aio::ConnectionManager;
use tower_http::{
    cors::CorsLayer,
    request_id::{MakeRequestId, RequestId},
    sensitive_headers::{SetSensitiveRequestHeadersLayer, SetSensitiveResponseHeadersLayer},
    trace::{DefaultOnFailure, TraceLayer},
};
use tracing::Span;
use uuid::Uuid;

use crate::AppState;
use crate::errors::{ApiError, ProblemDetails};
use crate::metrics::{normalize_route_label, record_http_request};

/// Header name for request correlation IDs.
pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

/// Header name for Hosted Checkout `client_secret` authentication.
pub const CHECKOUT_SECRET_HEADER: HeaderName = HeaderName::from_static("x-checkout-secret");

const SLIDING_WINDOW_LUA: &str = r#"
local key = KEYS[1]
local now = tonumber(ARGV[1])
local window_ms = tonumber(ARGV[2])
local limit = tonumber(ARGV[3])
local member = ARGV[4]
redis.call('ZREMRANGEBYSCORE', key, '-inf', now - window_ms)
local count = redis.call('ZCARD', key)
if count >= limit then
    local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
    local retry_ms = window_ms
    if oldest[2] then
        local elapsed = now - tonumber(oldest[2])
        if elapsed < window_ms then
            retry_ms = window_ms - elapsed
        else
            retry_ms = 1000
        end
    end
    return {0, retry_ms}
end
redis.call('ZADD', key, now, member)
redis.call('PEXPIRE', key, window_ms)
return {1, 0}
"#;

/// Generates UUIDv7 `X-Request-Id` values when absent from incoming requests.
#[derive(Debug, Clone, Copy, Default)]
pub struct MakeUuidV7RequestId;

impl MakeRequestId for MakeUuidV7RequestId {
    fn make_request_id<B>(&mut self, _request: &Request<B>) -> Option<RequestId> {
        let id = Uuid::now_v7().to_string();
        HeaderValue::from_str(&id).ok().map(RequestId::new)
    }
}

/// Sensitive header names redacted from `tower-http` tracing logs.
#[must_use]
pub fn sensitive_headers() -> Arc<[HeaderName]> {
    Arc::from([
        header::AUTHORIZATION,
        header::COOKIE,
        header::SET_COOKIE,
        HeaderName::from_static("x-api-key"),
        HeaderName::from_static("x-aegis-signature"),
        HeaderName::from_static("x-vault-service-token"),
        CHECKOUT_SECRET_HEADER,
    ])
}

/// Builds the sensitive request header redaction layer.
#[must_use]
pub fn sensitive_request_headers_layer() -> SetSensitiveRequestHeadersLayer {
    SetSensitiveRequestHeadersLayer::from_shared(sensitive_headers())
}

/// Builds the sensitive response header redaction layer.
#[must_use]
pub fn sensitive_response_headers_layer() -> SetSensitiveResponseHeadersLayer {
    SetSensitiveResponseHeadersLayer::from_shared(sensitive_headers())
}

/// Type alias for the PII-safe AegisPay `TraceLayer`.
pub type AegisTraceLayer = TraceLayer<
    tower_http::classify::SharedClassifier<tower_http::classify::ServerErrorsAsFailures>,
    fn(&Request<Body>) -> Span,
    fn(&Request<Body>, &Span),
    fn(&Response<Body>, Duration, &Span),
    (),
    (),
    DefaultOnFailure,
>;

fn trace_make_span(req: &Request<Body>) -> Span {
    let request_id = req
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown");
    let safe_path = redact_pan_tokens(req.uri().path());
    tracing::info_span!(
        "http_request",
        method = %req.method(),
        path = %safe_path,
        request_id = %request_id,
    )
}

fn trace_on_request(_req: &Request<Body>, _span: &Span) {
    tracing::debug!("request started");
}

fn trace_on_response(res: &Response<Body>, latency: Duration, _span: &Span) {
    let latency_ms = u64::try_from(latency.as_millis()).unwrap_or(u64::MAX);
    tracing::info!(
        status = res.status().as_u16(),
        latency_ms = latency_ms,
        "request completed"
    );
}

/// Builds the structured `tower-http` [`TraceLayer`] that logs method, path, status, latency, and `request_id`
/// while never logging raw headers, secrets, or PANs.
#[must_use]
pub fn build_trace_layer() -> AegisTraceLayer {
    TraceLayer::new_for_http()
        .make_span_with(trace_make_span as fn(&Request<Body>) -> Span)
        .on_request(trace_on_request as fn(&Request<Body>, &Span))
        .on_response(trace_on_response as fn(&Response<Body>, Duration, &Span))
        .on_body_chunk(())
        .on_eos(())
}

/// Builds the strict CORS layer allowlisting `WEB_ORIGIN` (comma-separated) with `allow_credentials(true)`.
pub fn build_cors_layer(web_origin: &str) -> CorsLayer {
    let origins: Vec<HeaderValue> = web_origin
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();

    let mut layer = CorsLayer::new()
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("idempotency-key"),
            REQUEST_ID_HEADER,
            CHECKOUT_SECRET_HEADER,
        ])
        .expose_headers([REQUEST_ID_HEADER, header::RETRY_AFTER])
        .allow_credentials(true);

    if !origins.is_empty() {
        layer = layer.allow_origin(origins);
    }

    layer
}

/// Sliding-window rate-limit policy for a route bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitRule {
    /// Maximum allowed requests within `window`.
    pub max_requests: u32,
    /// Sliding window duration.
    pub window: Duration,
}

/// Tunable rate-limit thresholds for all protected API buckets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitConfig {
    /// Valkey key prefix (isolated per environment or test).
    pub key_prefix: String,
    /// `POST /v1/auth/login` per-IP sliding window.
    pub auth_login: RateLimitRule,
    /// `POST /v1/public/sandbox/checkout` per-IP sliding window.
    pub sandbox_checkout: RateLimitRule,
    /// `POST /v1/payment_intents/{id}/confirm` per-IP sliding window.
    pub checkout_confirm: RateLimitRule,
    /// Merchant M2M endpoints per-merchant sliding window.
    pub merchant_m2m: RateLimitRule,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            key_prefix: "aegis:rl".to_owned(),
            auth_login: RateLimitRule {
                max_requests: 10,
                window: Duration::from_secs(60),
            },
            sandbox_checkout: RateLimitRule {
                max_requests: 20,
                window: Duration::from_secs(60),
            },
            checkout_confirm: RateLimitRule {
                max_requests: 30,
                window: Duration::from_secs(60),
            },
            merchant_m2m: RateLimitRule {
                max_requests: 100,
                window: Duration::from_secs(1),
            },
        }
    }
}

/// Outcome of a rate-limit check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitDecision {
    /// Request permitted.
    Allowed,
    /// Limit exceeded; caller should wait `retry_after_secs` seconds.
    Limited {
        /// Suggested `Retry-After` header value in seconds.
        retry_after_secs: u64,
    },
}

/// Valkey-backed sliding-window rate limiter with an automatic in-memory fallback.
#[derive(Clone)]
pub struct RateLimiter {
    config: RateLimitConfig,
    valkey: Option<ConnectionManager>,
    memory: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl std::fmt::Debug for RateLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RateLimiter")
            .field("config", &self.config)
            .field("valkey_enabled", &self.valkey.is_some())
            .finish()
    }
}

impl RateLimiter {
    /// Creates an in-memory-only [`RateLimiter`].
    #[must_use]
    pub fn in_memory(config: RateLimitConfig) -> Self {
        Self {
            config,
            valkey: None,
            memory: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Creates a [`RateLimiter`] backed by an optional Valkey [`ConnectionManager`].
    #[must_use]
    pub fn new(valkey: Option<ConnectionManager>, config: RateLimitConfig) -> Self {
        Self {
            config,
            valkey,
            memory: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Borrows the active [`RateLimitConfig`].
    #[must_use]
    pub const fn config(&self) -> &RateLimitConfig {
        &self.config
    }

    /// Checks and records one request against `(bucket, subject)` using `rule`.
    pub async fn check(
        &self,
        bucket: &str,
        subject: &str,
        rule: RateLimitRule,
    ) -> Result<(), ApiError> {
        let decision = self.check_decision(bucket, subject, rule).await;
        match decision {
            RateLimitDecision::Allowed => Ok(()),
            RateLimitDecision::Limited { retry_after_secs } => Err(ApiError::rate_limited(
                retry_after_secs,
                format!("Rate limit exceeded for {bucket}; retry after {retry_after_secs}s"),
            )),
        }
    }

    /// Evaluates `(bucket, subject)` and returns a [`RateLimitDecision`].
    pub async fn check_decision(
        &self,
        bucket: &str,
        subject: &str,
        rule: RateLimitRule,
    ) -> RateLimitDecision {
        if rule.max_requests == 0 {
            return RateLimitDecision::Limited {
                retry_after_secs: rule.window.as_secs().max(1),
            };
        }

        let key = format!("{}:{bucket}:{subject}", self.config.key_prefix);
        if let Some(manager) = &self.valkey {
            match self.check_valkey(manager, &key, rule).await {
                Ok(decision) => return decision,
                Err(err) => {
                    tracing::warn!(
                        bucket = %bucket,
                        error = %err,
                        "Valkey rate limiter failed; falling back to in-memory limiter"
                    );
                }
            }
        }

        self.check_memory(&key, rule)
    }

    async fn check_valkey(
        &self,
        manager: &ConnectionManager,
        key: &str,
        rule: RateLimitRule,
    ) -> Result<RateLimitDecision, redis::RedisError> {
        let mut conn = manager.clone();

        let now_ms = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(i64::MAX);
        let window_ms = i64::try_from(rule.window.as_millis())
            .unwrap_or(60_000)
            .max(1);
        let limit = i64::from(rule.max_requests);
        let member = format!("{now_ms}:{}", Uuid::now_v7());

        let (allowed, retry_ms): (i64, i64) = redis::cmd("EVAL")
            .arg(SLIDING_WINDOW_LUA)
            .arg(1_i32)
            .arg(key)
            .arg(now_ms)
            .arg(window_ms)
            .arg(limit)
            .arg(member)
            .query_async(&mut conn)
            .await?;

        if allowed == 1 {
            Ok(RateLimitDecision::Allowed)
        } else {
            let secs = u64::try_from((retry_ms.max(1000) + 999) / 1000).unwrap_or(1);
            Ok(RateLimitDecision::Limited {
                retry_after_secs: secs.max(1),
            })
        }
    }

    fn check_memory(&self, key: &str, rule: RateLimitRule) -> RateLimitDecision {
        let now = Instant::now();
        let Ok(mut map) = self.memory.lock() else {
            return RateLimitDecision::Allowed;
        };

        let queue = map.entry(key.to_owned()).or_default();
        while let Some(&oldest) = queue.front() {
            if now.duration_since(oldest) >= rule.window {
                queue.pop_front();
            } else {
                break;
            }
        }

        if queue.len() >= usize::try_from(rule.max_requests).unwrap_or(usize::MAX) {
            let retry_after_secs = queue.front().map_or(1, |&oldest| {
                let remaining = rule.window.saturating_sub(now.duration_since(oldest));
                remaining.as_secs().max(1)
            });
            return RateLimitDecision::Limited { retry_after_secs };
        }

        queue.push_back(now);
        RateLimitDecision::Allowed
    }
}

/// Best-effort client IP extractor that works both behind `ConnectInfo` and in `oneshot` tests.
#[derive(Debug, Clone)]
pub struct ClientIp(pub String);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let connect_addr = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0);
        Ok(Self(extract_client_ip(&parts.headers, connect_addr)))
    }
}

/// Extracts a best-effort client IP address for rate limiting and audit logs.
#[must_use]
pub fn extract_client_ip(headers: &HeaderMap, connect_addr: Option<SocketAddr>) -> String {
    if let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return forwarded.to_owned();
    }

    if let Some(real_ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return real_ip.to_owned();
    }

    connect_addr.map_or_else(|| "127.0.0.1".to_owned(), |addr| addr.ip().to_string())
}

/// Extracts an optional `User-Agent` header safely.
#[must_use]
pub fn extract_user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(256).collect())
}

/// Axum middleware that records Prometheus request metrics and enriches RFC 9457 error responses
/// with `request_id` (`X-Request-Id`) and `instance` (URI path).
pub async fn metrics_and_problem_enrichment(
    State(_state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let started_at = Instant::now();
    let method = req.method().as_str().to_owned();
    let path = req.uri().path().to_owned();
    let route_label = normalize_route_label(&path);
    let request_id = req
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let connect_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0);
    let _ = connect_ip;

    let mut response = next.run(req).await;
    let status = response.status();
    record_http_request(&method, &route_label, status.as_u16(), started_at.elapsed());

    if let Some(ref rid) = request_id
        && !response.headers().contains_key(&REQUEST_ID_HEADER)
        && let Ok(val) = HeaderValue::from_str(rid)
    {
        response.headers_mut().insert(REQUEST_ID_HEADER, val);
    }

    if status.is_client_error() || status.is_server_error() {
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();

        if content_type.starts_with("application/problem+json") {
            let (mut parts, body) = response.into_parts();
            if let Ok(bytes) = to_bytes(body, 64 * 1024).await
                && let Ok(mut problem) = serde_json::from_slice::<ProblemDetails>(&bytes)
            {
                if problem.instance.is_none() {
                    problem.instance = Some(path);
                }
                if problem.request_id.is_none() {
                    problem.request_id = request_id;
                }
                if let Ok(serialized) = serde_json::to_vec(&problem) {
                    parts.headers.remove(header::CONTENT_LENGTH);
                    return Response::from_parts(parts, Body::from(serialized));
                }
                return Response::from_parts(parts, Body::from(bytes));
            }
            return Response::from_parts(parts, Body::empty());
        }

        if status == StatusCode::PAYLOAD_TOO_LARGE {
            let mut resp = ApiError::payload_too_large("Request body exceeds the 64 KB size limit")
                .into_response();
            if let Some(ref rid) = request_id
                && let Ok(val) = HeaderValue::from_str(rid)
            {
                resp.headers_mut().insert(REQUEST_ID_HEADER, val);
            }
            return resp;
        }

        if status == StatusCode::REQUEST_TIMEOUT {
            let mut resp = ApiError::gateway_timeout(
                "REQUEST_TIMEOUT",
                "Request exceeded the 30-second server timeout",
            )
            .into_response();
            if let Some(ref rid) = request_id
                && let Ok(val) = HeaderValue::from_str(rid)
            {
                resp.headers_mut().insert(REQUEST_ID_HEADER, val);
            }
            return resp;
        }
    }

    response
}
