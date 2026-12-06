//! Axum HTTP routes, validation, CORS, SSRF egress allowlist, and detokenizing proxy.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use domain::ids::VaultTokenId;
use domain::intent::CardBrand;
use domain::secrets::validate_luhn;
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tower_http::{
    cors::CorsLayer,
    sensitive_headers::{SetSensitiveRequestHeadersLayer, SetSensitiveResponseHeadersLayer},
    trace::TraceLayer,
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{SecretBuffer, VaultCrypto, constant_time_token_eq, zeroize_json_value};
use crate::store::{DEFAULT_CVV_TTL, StoredToken, VaultStore};

const MAX_BODY_BYTES: usize = 64 * 1024;
const OUTBOUND_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const OUTBOUND_REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

/// Configuration for initializing the `vault-proxy` service and router.
pub struct VaultConfig {
    /// Master key raw string from `VAULT_MASTER_KEY`.
    pub master_key: SecretBuffer,
    /// Fingerprint HMAC key raw string from `VAULT_FINGERPRINT_KEY`.
    pub fingerprint_key: SecretBuffer,
    /// Internal service token from `VAULT_SERVICE_TOKEN`.
    pub service_token: SecretBuffer,
    /// Comma-separated allowlisted egress hosts (`VAULT_ALLOWED_EGRESS_HOSTS`).
    pub allowed_egress_hosts: String,
    /// Allowed browser origin (`WEB_ORIGIN`) for tokenization CORS.
    pub web_origin: Option<String>,
    /// Ephemeral CVV retention TTL.
    pub cvv_ttl: Duration,
}

impl fmt::Debug for VaultConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultConfig")
            .field("master_key", &"[REDACTED]")
            .field("fingerprint_key", &"[REDACTED]")
            .field("service_token", &"[REDACTED]")
            .field("allowed_egress_hosts", &self.allowed_egress_hosts)
            .field("web_origin", &self.web_origin)
            .field("cvv_ttl_secs", &self.cvv_ttl.as_secs())
            .finish()
    }
}

impl VaultConfig {
    /// Builds a [`VaultConfig`] from environment variables with local dev defaults where appropriate.
    pub fn from_env() -> Result<Self, String> {
        let master_key = std::env::var("VAULT_MASTER_KEY")
            .map_err(|_| "VAULT_MASTER_KEY environment variable is required".to_owned())?;
        let fingerprint_key = std::env::var("VAULT_FINGERPRINT_KEY")
            .map_err(|_| "VAULT_FINGERPRINT_KEY environment variable is required".to_owned())?;
        let service_token = std::env::var("VAULT_SERVICE_TOKEN")
            .map_err(|_| "VAULT_SERVICE_TOKEN environment variable is required".to_owned())?;
        let allowed_egress_hosts = std::env::var("VAULT_ALLOWED_EGRESS_HOSTS")
            .unwrap_or_else(|_| "pop-simulator:8090,api.stripe.com".to_owned());
        let web_origin = std::env::var("WEB_ORIGIN").ok();

        Ok(Self {
            master_key: SecretBuffer::new(master_key),
            fingerprint_key: SecretBuffer::new(fingerprint_key),
            service_token: SecretBuffer::new(service_token),
            allowed_egress_hosts,
            web_origin,
            cvv_ttl: DEFAULT_CVV_TTL,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AllowedHost {
    host: String,
    port: Option<u16>,
}

/// Shared application state for `vault-proxy` HTTP handlers.
#[derive(Clone)]
pub struct AppState {
    crypto: Arc<VaultCrypto>,
    store: Arc<VaultStore>,
    service_token: Arc<SecretBuffer>,
    allowed_egress_hosts: Arc<Vec<AllowedHost>>,
    http_client: reqwest::Client,
}

impl fmt::Debug for AppState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppState")
            .field("crypto", &self.crypto)
            .field("store", &self.store)
            .field("service_token", &"[REDACTED]")
            .field("allowed_egress_hosts", &self.allowed_egress_hosts)
            .finish()
    }
}

impl AppState {
    /// Constructs a new [`AppState`] from [`VaultConfig`].
    pub fn from_config(config: &VaultConfig) -> Result<Self, String> {
        let crypto = VaultCrypto::from_env_strings(
            config.master_key.expose(),
            config.fingerprint_key.expose(),
        )
        .map_err(|err| format!("failed to initialize vault cryptography: {err}"))?;

        if config.service_token.is_empty() {
            return Err("VAULT_SERVICE_TOKEN must not be empty".to_owned());
        }

        let allowed_egress_hosts = parse_allowed_hosts(&config.allowed_egress_hosts);
        let http_client = reqwest::Client::builder()
            .redirect(Policy::none())
            .connect_timeout(OUTBOUND_CONNECT_TIMEOUT)
            .timeout(OUTBOUND_REQUEST_TIMEOUT)
            .build()
            .map_err(|err| format!("failed to build hardened HTTP client: {err}"))?;

        Ok(Self {
            crypto: Arc::new(crypto),
            store: Arc::new(VaultStore::with_cvv_ttl(config.cvv_ttl)),
            service_token: Arc::new(config.service_token.clone()),
            allowed_egress_hosts: Arc::new(allowed_egress_hosts),
            http_client,
        })
    }

    /// Borrows the underlying [`VaultStore`] (primarily for tests and diagnostics).
    #[must_use]
    pub fn store(&self) -> &VaultStore {
        &self.store
    }
}

/// Builds the complete Axum [`Router`] with strict CORS, body limits, and non-PII tracing.
pub fn build_router(state: AppState, web_origin: Option<&str>) -> Result<Router, String> {
    let cors = build_tokenization_cors(web_origin)?;

    let tokenize_routes = Router::new()
        .route("/vault/v1/tokens", post(handle_tokenize))
        .route("/healthz", get(handle_healthz))
        .layer(cors);

    let proxy_routes = Router::new().route("/vault/v1/proxy/forward", post(handle_proxy_forward));

    let sensitive_headers: Arc<[HeaderName]> = Arc::from([
        header::AUTHORIZATION,
        header::COOKIE,
        HeaderName::from_static("x-vault-service-token"),
    ]);

    let trace_layer = TraceLayer::new_for_http()
        .make_span_with(|request: &Request<_>| {
            tracing::info_span!(
                "vault_http_request",
                method = %request.method(),
                path = %request.uri().path(),
            )
        })
        .on_request(|_request: &Request<_>, _span: &tracing::Span| {
            tracing::info!("received vault request");
        })
        .on_response(
            |response: &Response<_>, latency: Duration, _span: &tracing::Span| {
                tracing::info!(
                    status = response.status().as_u16(),
                    latency_ms = latency.as_millis(),
                    "completed vault request"
                );
            },
        );

    Ok(tokenize_routes
        .merge(proxy_routes)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(SetSensitiveResponseHeadersLayer::from_shared(Arc::clone(
            &sensitive_headers,
        )))
        .layer(SetSensitiveRequestHeadersLayer::from_shared(
            sensitive_headers,
        ))
        .layer(trace_layer)
        .with_state(state))
}

fn build_tokenization_cors(web_origin: Option<&str>) -> Result<CorsLayer, String> {
    let mut origins = Vec::new();
    let mut seen = HashSet::new();

    for candidate in [
        web_origin.unwrap_or("http://localhost:3000"),
        "http://localhost:3000",
        "http://127.0.0.1:3000",
    ] {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            let header_val = HeaderValue::from_str(trimmed)
                .map_err(|_| format!("invalid WEB_ORIGIN header value: {trimmed}"))?;
            origins.push(header_val);
        }
    }

    Ok(CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::POST, Method::GET, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE, header::ACCEPT]))
}

#[derive(Deserialize)]
struct TokenizeRequest {
    pan: SecretBuffer,
    cvv: SecretBuffer,
    exp_month: u8,
    exp_year: u16,
    #[serde(default)]
    cardholder_name: Option<SecretBuffer>,
}

impl fmt::Debug for TokenizeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenizeRequest")
            .field("pan", &"[REDACTED]")
            .field("cvv", &"[REDACTED]")
            .field("exp_month", &self.exp_month)
            .field("exp_year", &self.exp_year)
            .field(
                "cardholder_name",
                &self.cardholder_name.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

/// Response returned by `POST /vault/v1/tokens`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenizeResponse {
    /// Opaque vault token identifier (`tok_...`).
    pub token_id: VaultTokenId,
    /// First 6 digits of the tokenized PAN.
    pub bin: String,
    /// Last 4 digits of the tokenized PAN.
    pub last4: String,
    /// Detected card network brand.
    pub brand: CardBrand,
    /// Card expiration month (`1..=12`).
    pub exp_month: u8,
    /// Card expiration 4-digit year.
    pub exp_year: u16,
    /// Keyed HMAC-SHA256 fingerprint digest.
    pub fingerprint: String,
}

#[derive(Debug, Deserialize)]
struct ProxyForwardRequest {
    target_url: String,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    headers: Option<HashMap<String, String>>,
    #[serde(default)]
    body: Option<serde_json::Value>,
}

/// Response returned by `POST /vault/v1/proxy/forward`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyForwardResponse {
    /// HTTP status code returned by the allowlisted upstream endpoint.
    pub status: u16,
    /// Sanitized JSON or text response body from upstream (never contains raw PAN).
    pub body: serde_json::Value,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: &'static str,
    message: &'static str,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
}

impl ApiError {
    const fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                error: self.code,
                message: self.message,
            }),
        )
            .into_response()
    }
}

async fn handle_healthz() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ok",
            "service": "vault-proxy"
        })),
    )
}

async fn handle_tokenize(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<(StatusCode, Json<TokenizeResponse>), ApiError> {
    let req: TokenizeRequest = serde_json::from_slice(&body).map_err(|_| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "malformed card tokenization payload",
        )
    })?;

    let cleaned_pan = sanitize_pan(&req.pan);
    let pan_digits = cleaned_pan.expose();

    if !(13..=19).contains(&pan_digits.len())
        || !pan_digits.bytes().all(|b| b.is_ascii_digit())
        || !validate_luhn(pan_digits)
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "card number failed validation",
        ));
    }

    if !(1..=12).contains(&req.exp_month) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "expiration month must be between 1 and 12",
        ));
    }

    let now = OffsetDateTime::now_utc();
    let current_year = u16::try_from(now.year()).unwrap_or(u16::MAX);
    let current_month = u8::from(now.month());
    if req.exp_year > 9999
        || req.exp_year < current_year
        || (req.exp_year == current_year && req.exp_month < current_month)
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "card is expired",
        ));
    }

    let brand = detect_card_brand(pan_digits);
    let cvv_str = req.cvv.expose();
    let cvv_valid = cvv_str.bytes().all(|b| b.is_ascii_digit())
        && match brand {
            CardBrand::Amex => cvv_str.len() == 4,
            _ => (3..=4).contains(&cvv_str.len()),
        };

    if !cvv_valid {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "security code is invalid",
        ));
    }

    let Some(bin_slice) = pan_digits.get(..6) else {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "card number failed validation",
        ));
    };
    let last4_start = pan_digits.len().saturating_sub(4);
    let Some(last4_slice) = pan_digits.get(last4_start..) else {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_card_data",
            "card number failed validation",
        ));
    };
    let bin = bin_slice.to_owned();
    let last4 = last4_slice.to_owned();

    let encrypted_pan = state.crypto.encrypt_pan(&cleaned_pan).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "vault_error",
            "failed to encrypt card number",
        )
    })?;
    let fingerprint = state.crypto.fingerprint_pan(&cleaned_pan).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "vault_error",
            "failed to fingerprint card number",
        )
    })?;

    let token_id =
        VaultTokenId::parse(format!("tok_{}", uuid::Uuid::now_v7().simple())).map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "vault_error",
                "failed to mint vault token identifier",
            )
        })?;

    let record = StoredToken {
        encrypted_pan,
        fingerprint: fingerprint.clone(),
        bin: bin.clone(),
        last4: last4.clone(),
        brand,
        exp_month: req.exp_month,
        exp_year: req.exp_year,
    };

    state
        .store
        .insert(&token_id, record, req.cvv.clone())
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "vault_error",
                "failed to persist vault token",
            )
        })?;

    tracing::info!(
        token_id = %token_id,
        brand = %brand,
        last4 = %last4,
        "tokenized card into isolated vault"
    );

    Ok((
        StatusCode::CREATED,
        Json(TokenizeResponse {
            token_id,
            bin,
            last4,
            brand,
            exp_month: req.exp_month,
            exp_year: req.exp_year,
            fingerprint,
        }),
    ))
}

async fn handle_proxy_forward(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<ProxyForwardResponse>), ApiError> {
    let provided_token = headers
        .get("x-vault-service-token")
        .and_then(|val| val.to_str().ok())
        .unwrap_or("");

    if !constant_time_token_eq(provided_token, state.service_token.expose()) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or invalid vault service token",
        ));
    }

    let req: ProxyForwardRequest = serde_json::from_slice(&body).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "malformed proxy forward payload",
        )
    })?;

    let target_url = Url::parse(req.target_url.trim()).map_err(|_| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "egress_forbidden",
            "target url is invalid or not allowlisted",
        )
    })?;

    if !is_url_allowlisted(&target_url, &state.allowed_egress_hosts) {
        let host_label = target_url.host_str().unwrap_or("unknown");
        tracing::warn!(
            target_host = %host_label,
            "blocked vault proxy egress attempt to non-allowlisted host"
        );
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "egress_forbidden",
            "target host is not in VAULT_ALLOWED_EGRESS_HOSTS",
        ));
    }

    let method = parse_outbound_method(req.method.as_deref())?;

    let mut decrypted_pans: Vec<SecretBuffer> = Vec::new();
    let mut detokenized_body = match req.body {
        Some(mut value) => {
            detokenize_json_value(&state, &mut value, &mut decrypted_pans)?;
            Some(value)
        }
        None => None,
    };

    let mut request_builder = state.http_client.request(method, target_url.clone());

    let mut has_content_type = false;
    if let Some(ref extra_headers) = req.headers {
        for (raw_name, raw_val) in extra_headers {
            let lower = raw_name.trim().to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "x-vault-service-token"
            ) {
                continue;
            }
            if lower == "content-type" {
                has_content_type = true;
            }
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(raw_name.trim().as_bytes()),
                HeaderValue::from_str(raw_val.trim()),
            ) {
                request_builder = request_builder.header(name, val);
            }
        }
    }

    if let Some(ref mut json_val) = detokenized_body {
        let serialized_res = serde_json::to_vec(json_val);
        // Zeroize the intermediate JSON Value tree immediately regardless of serialization outcome.
        zeroize_json_value(json_val);
        let serialized = serialized_res.map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "serialization_error",
                "failed to serialize outbound payload",
            )
        })?;
        if !has_content_type {
            request_builder = request_builder.header(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
        }
        request_builder = request_builder.body(serialized);
    }

    let upstream_res = request_builder.send().await.map_err(|_| {
        tracing::warn!(
            target_host = %target_url.host_str().unwrap_or("unknown"),
            "upstream request via vault proxy failed"
        );
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "upstream processor request failed",
        )
    })?;

    let upstream_status = upstream_res.status().as_u16();
    let upstream_bytes = upstream_res.bytes().await.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "failed to read upstream response body",
        )
    })?;

    let mut parsed_response = if upstream_bytes.is_empty() {
        serde_json::Value::Null
    } else if let Ok(json_body) = serde_json::from_slice::<serde_json::Value>(&upstream_bytes) {
        json_body
    } else {
        let text = String::from_utf8_lossy(&upstream_bytes).into_owned();
        serde_json::Value::String(text)
    };

    if !decrypted_pans.is_empty() {
        scrub_pans_from_value(&mut parsed_response, &decrypted_pans);
    }
    drop(decrypted_pans);

    tracing::info!(
        target_host = %target_url.host_str().unwrap_or("unknown"),
        upstream_status,
        "completed detokenized proxy forward"
    );

    Ok((
        StatusCode::OK,
        Json(ProxyForwardResponse {
            status: upstream_status,
            body: parsed_response,
        }),
    ))
}

fn sanitize_pan(raw: &SecretBuffer) -> SecretBuffer {
    let mut cleaned = String::with_capacity(raw.expose().len());
    for ch in raw.expose().chars() {
        if ch != ' ' && ch != '-' {
            cleaned.push(ch);
        }
    }
    SecretBuffer::new(cleaned)
}

fn detect_card_brand(digits: &str) -> CardBrand {
    if digits.starts_with('4') {
        return CardBrand::Visa;
    }

    if let Some(prefix2_str) = digits.get(..2)
        && let Ok(prefix2) = prefix2_str.parse::<u16>()
    {
        if (51..=55).contains(&prefix2) {
            return CardBrand::Mastercard;
        }
        if prefix2 == 34 || prefix2 == 37 {
            return CardBrand::Amex;
        }
        if prefix2 == 65 {
            return CardBrand::Discover;
        }
    }

    if let Some(prefix3_str) = digits.get(..3)
        && let Ok(prefix3) = prefix3_str.parse::<u16>()
        && (644..=649).contains(&prefix3)
    {
        return CardBrand::Discover;
    }

    if let Some(prefix4_str) = digits.get(..4)
        && let Ok(prefix4) = prefix4_str.parse::<u16>()
    {
        if (2221..=2720).contains(&prefix4) {
            return CardBrand::Mastercard;
        }
        if prefix4 == 6011 {
            return CardBrand::Discover;
        }
    }

    CardBrand::Unknown
}

fn parse_outbound_method(raw: Option<&str>) -> Result<Method, ApiError> {
    let candidate = raw.unwrap_or("POST").trim().to_ascii_uppercase();
    match candidate.as_str() {
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "GET" => Ok(Method::GET),
        "DELETE" => Ok(Method::DELETE),
        _ => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "unsupported HTTP method for proxy forward",
        )),
    }
}

fn parse_allowed_hosts(raw: &str) -> Vec<AllowedHost> {
    raw.split(',')
        .filter_map(|entry| {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Some(rest) = trimmed.strip_prefix('[') {
                if let Some((host, port_part)) = rest.split_once("]:") {
                    let port = port_part.parse::<u16>().ok()?;
                    return Some(AllowedHost {
                        host: host.to_ascii_lowercase(),
                        port: Some(port),
                    });
                }
                let host = rest.strip_suffix(']').unwrap_or(rest);
                return Some(AllowedHost {
                    host: host.to_ascii_lowercase(),
                    port: None,
                });
            }

            if let Some((host, port_str)) = trimmed.rsplit_once(':')
                && !host.contains(':')
                && let Ok(port) = port_str.parse::<u16>()
            {
                return Some(AllowedHost {
                    host: host.to_ascii_lowercase(),
                    port: Some(port),
                });
            }

            Some(AllowedHost {
                host: trimmed.to_ascii_lowercase(),
                port: None,
            })
        })
        .collect()
}

fn is_url_allowlisted(url: &Url, allowed: &[AllowedHost]) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(raw_host) = url.host_str() else {
        return false;
    };
    let Some(port) = url.port_or_known_default() else {
        return false;
    };

    let normalized_host = raw_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw_host)
        .to_ascii_lowercase();

    allowed.iter().any(|entry| {
        entry.host == normalized_host && entry.port.is_none_or(|allowed_port| allowed_port == port)
    })
}

fn detokenize_json_value(
    state: &AppState,
    value: &mut serde_json::Value,
    decrypted_pans: &mut Vec<SecretBuffer>,
) -> Result<(), ApiError> {
    match value {
        serde_json::Value::String(s) => {
            if s.contains("{{token:") || s.contains("{{cvv:") {
                let replaced = substitute_placeholders(state, s, decrypted_pans)?;
                s.zeroize();
                *s = replaced.into_inner_for_serialization();
            }
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                detokenize_json_value(state, item, decrypted_pans)?;
            }
            Ok(())
        }
        serde_json::Value::Object(map) => {
            for entry in map.values_mut() {
                detokenize_json_value(state, entry, decrypted_pans)?;
            }
            Ok(())
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            Ok(())
        }
    }
}

trait IntoSerializedString {
    fn into_inner_for_serialization(self) -> String;
}

impl IntoSerializedString for Zeroizing<String> {
    fn into_inner_for_serialization(mut self) -> String {
        std::mem::take(&mut *self)
    }
}

fn substitute_placeholders(
    state: &AppState,
    input: &str,
    decrypted_pans: &mut Vec<SecretBuffer>,
) -> Result<Zeroizing<String>, ApiError> {
    let mut output = Zeroizing::new(String::with_capacity(input.len()));
    let mut cursor = input;

    while let Some(open_idx) = cursor.find("{{") {
        if let Some(prefix) = cursor.get(..open_idx) {
            output.push_str(prefix);
        }
        let Some(after_open) = cursor.get(open_idx + 2..) else {
            break;
        };
        let Some(close_idx) = after_open.find("}}") else {
            if let Some(rest) = cursor.get(open_idx..) {
                output.push_str(rest);
            }
            cursor = "";
            break;
        };

        let Some(placeholder) = after_open.get(..close_idx) else {
            break;
        };
        if let Some(token_id) = placeholder.strip_prefix("token:") {
            let stored = state
                .store
                .get_token(token_id)
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "vault_error",
                        "failed to access vault storage",
                    )
                })?
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::NOT_FOUND,
                        "token_not_found",
                        "vault token not found",
                    )
                })?;

            let pan = state
                .crypto
                .decrypt_pan(&stored.encrypted_pan)
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "vault_error",
                        "failed to decrypt vault token",
                    )
                })?;
            output.push_str(pan.expose());
            decrypted_pans.push(pan);
        } else if let Some(token_id) = placeholder.strip_prefix("cvv:") {
            let token_exists = state
                .store
                .get_token(token_id)
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "vault_error",
                        "failed to access vault storage",
                    )
                })?
                .is_some();

            if !token_exists {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "token_not_found",
                    "vault token not found",
                ));
            }

            if let Some(cvv) = state.store.get_ephemeral_cvv(token_id).map_err(|_| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "vault_error",
                    "failed to access ephemeral cvv cache",
                )
            })? {
                output.push_str(cvv.expose());
            }
        } else {
            output.push_str("{{");
            output.push_str(placeholder);
            output.push_str("}}");
        }

        cursor = after_open.get(close_idx + 2..).unwrap_or("");
    }

    output.push_str(cursor);
    Ok(output)
}

fn scrub_pans_from_value(value: &mut serde_json::Value, pans: &[SecretBuffer]) {
    match value {
        serde_json::Value::String(s) => {
            for pan in pans {
                let raw = pan.expose();
                if !raw.is_empty() && s.contains(raw) {
                    *s = s.replace(raw, "[REDACTED]");
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                scrub_pans_from_value(item, pans);
            }
        }
        serde_json::Value::Object(map) => {
            for entry in map.values_mut() {
                scrub_pans_from_value(entry, pans);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}
