//! Axum HTTP server implementation for the deterministic Mock PoP Simulator.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::RwLock;
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use domain::secrets::validate_luhn;

use crate::models::{
    FaultInjectionState, FaultInjectionUpdate, MAGIC_CARD_3DS, MAGIC_CARD_APPROVE,
    MAGIC_CARD_FRAUD, MAGIC_CARD_INSUFFICIENT_FUNDS, MAGIC_CARD_SOFT_DECLINE_PRIMARY,
    MAGIC_CARD_TIMEOUT, PROVIDER_BACKUP, PROVIDER_PRIMARY, SimAuthorizeRequest,
    SimAuthorizeResponse, SimCaptureRequest, SimCaptureResponse, SimInquiryResponse,
    SimRefundRequest, SimRefundResponse, SimVoidRequest, SimVoidResponse, WebhookSinkEvent,
    WebhookSinkListResponse,
};

const MAX_WEBHOOK_SINK_EVENTS: usize = 500;

#[derive(Debug, Clone)]
struct CachedJsonResponse {
    status: StatusCode,
    body: serde_json::Value,
}

#[derive(Debug, Clone)]
struct SimAttemptRecord {
    provider_id: String,
    pop_reference: String,
    status: String,
    authorized_amount: i64,
    captured_amount: i64,
    refunded_amount: i64,
    auth_code: Option<String>,
    decline_code: Option<String>,
    raw_code: Option<String>,
    message: Option<String>,
    cached_auth_response: CachedJsonResponse,
}

#[derive(Debug)]
struct AuthDecision {
    http_status: StatusCode,
    response_dto: SimAuthorizeResponse,
    record_status: String,
    captured_amount: i64,
    auth_code: Option<String>,
    decline_code: Option<String>,
    raw_code: Option<String>,
    message: Option<String>,
}

#[derive(Debug)]
struct SimulatorInner {
    attempts: HashMap<String, SimAttemptRecord>,
    pop_ref_to_attempt: HashMap<String, String>,
    captures_by_attempt: HashMap<String, CachedJsonResponse>,
    voids_by_attempt: HashMap<String, CachedJsonResponse>,
    refunds_by_id: HashMap<String, CachedJsonResponse>,
    fault_injection: BTreeMap<String, bool>,
    webhook_sink: VecDeque<WebhookSinkEvent>,
}

impl Default for SimulatorInner {
    fn default() -> Self {
        let mut fault_injection = BTreeMap::new();
        fault_injection.insert(PROVIDER_PRIMARY.to_owned(), false);
        fault_injection.insert(PROVIDER_BACKUP.to_owned(), false);
        Self {
            attempts: HashMap::new(),
            pop_ref_to_attempt: HashMap::new(),
            captures_by_attempt: HashMap::new(),
            voids_by_attempt: HashMap::new(),
            refunds_by_id: HashMap::new(),
            fault_injection,
            webhook_sink: VecDeque::new(),
        }
    }
}

/// Shared state for the `pop-simulator` Axum server.
#[derive(Debug, Clone)]
pub struct SimulatorState {
    inner: Arc<RwLock<SimulatorInner>>,
    timeout_delay: Duration,
    allowed_origins: Vec<String>,
}

impl Default for SimulatorState {
    fn default() -> Self {
        Self::new(
            Duration::from_millis(150),
            vec!["http://localhost:3000".to_owned()],
        )
    }
}

impl SimulatorState {
    /// Creates a new [`SimulatorState`] with configurable timeout card delay and CORS origins.
    #[must_use]
    pub fn new(timeout_delay: Duration, allowed_origins: Vec<String>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(SimulatorInner::default())),
            timeout_delay,
            allowed_origins,
        }
    }

    /// Reads configuration from `SIM_TIMEOUT_DELAY_MS` (default `150`) and `WEB_ORIGIN` (default `http://localhost:3000`).
    #[must_use]
    pub fn from_env() -> Self {
        let delay_ms = std::env::var("SIM_TIMEOUT_DELAY_MS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(150);

        let mut origins = vec![
            "http://localhost:3000".to_owned(),
            "http://127.0.0.1:3000".to_owned(),
        ];
        if let Ok(web_origin) = std::env::var("WEB_ORIGIN") {
            for item in web_origin.split(',') {
                let trimmed = item.trim();
                if !trimmed.is_empty() && !origins.iter().any(|existing| existing == trimmed) {
                    origins.push(trimmed.to_owned());
                }
            }
        }

        Self::new(Duration::from_millis(delay_ms), origins)
    }
}

/// Builds the complete `pop-simulator` Axum [`Router`] with CORS enabled.
pub fn router(state: SimulatorState) -> Router {
    let cors = build_cors_layer(&state.allowed_origins);

    Router::new()
        .route("/healthz", get(healthz))
        .route("/sim/v1/authorize", post(authorize_handler))
        .route("/sim/v1/capture", post(capture_handler))
        .route("/sim/v1/void", post(void_handler))
        .route("/sim/v1/refund", post(refund_handler))
        .route("/sim/v1/inquiry/{attempt_id}", get(inquiry_handler))
        .route(
            "/sim/v1/admin/fault-injection",
            get(get_fault_injection).post(set_fault_injection),
        )
        .route(
            "/sim/webhook-sink",
            post(post_webhook_sink)
                .get(get_webhook_sink)
                .delete(delete_webhook_sink),
        )
        .layer(cors)
        .with_state(state)
}

fn build_cors_layer(origins: &[String]) -> CorsLayer {
    let parsed_origins: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();

    let mut layer = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            HeaderName::from_static("content-type"),
            HeaderName::from_static("authorization"),
            HeaderName::from_static("idempotency-key"),
            HeaderName::from_static("x-idempotency-key"),
            HeaderName::from_static("x-aegis-signature"),
            HeaderName::from_static("x-aegis-event-id"),
        ]);

    if !parsed_origins.is_empty() {
        layer = layer.allow_origin(parsed_origins);
    }

    layer
}

async fn healthz() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ok",
            "service": "pop-simulator"
        })),
    )
}

fn json_response(status: StatusCode, body: serde_json::Value) -> Response {
    (status, Json(body)).into_response()
}

fn service_unavailable(provider_id: &str) -> Response {
    json_response(
        StatusCode::SERVICE_UNAVAILABLE,
        serde_json::json!({
            "error": "injected_fault_503",
            "provider_id": provider_id,
            "message": "Simulated upstream 503 outage"
        }),
    )
}

fn approved_decision(
    pop_reference: &str,
    auth_code: &str,
    amount_minor: i64,
    auto_capture: bool,
) -> AuthDecision {
    let status = if auto_capture {
        "CAPTURED".to_owned()
    } else {
        "AUTHORIZED".to_owned()
    };
    let captured_amount = if auto_capture { amount_minor } else { 0 };
    let dto = SimAuthorizeResponse {
        status: status.clone(),
        pop_reference: Some(pop_reference.to_owned()),
        auth_code: Some(auth_code.to_owned()),
        challenge_url: None,
        pareq: None,
        decline_code: None,
        raw_code: None,
        message: None,
        retryable_on_other_pop: false,
        captured_amount: auto_capture.then_some(amount_minor),
    };
    AuthDecision {
        http_status: StatusCode::OK,
        response_dto: dto,
        record_status: status,
        captured_amount,
        auth_code: Some(auth_code.to_owned()),
        decline_code: None,
        raw_code: None,
        message: None,
    }
}

fn hard_declined_decision(
    pop_reference: &str,
    decline_code: &str,
    raw_code: &str,
    message: &str,
) -> AuthDecision {
    let dto = SimAuthorizeResponse {
        status: "HARD_DECLINED".to_owned(),
        pop_reference: Some(pop_reference.to_owned()),
        auth_code: None,
        challenge_url: None,
        pareq: None,
        decline_code: Some(decline_code.to_owned()),
        raw_code: Some(raw_code.to_owned()),
        message: Some(message.to_owned()),
        retryable_on_other_pop: false,
        captured_amount: None,
    };
    AuthDecision {
        http_status: StatusCode::PAYMENT_REQUIRED,
        response_dto: dto,
        record_status: "FAILED".to_owned(),
        captured_amount: 0,
        auth_code: None,
        decline_code: Some(decline_code.to_owned()),
        raw_code: Some(raw_code.to_owned()),
        message: Some(message.to_owned()),
    }
}

async fn authorize_handler(
    State(state): State<SimulatorState>,
    Json(req): Json<SimAuthorizeRequest>,
) -> Response {
    let provider_id = req.provider_id.clone();
    let normalized_otp = req
        .three_ds_otp
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut guard = state.inner.write().await;

    if guard
        .fault_injection
        .get(&provider_id)
        .copied()
        .unwrap_or(false)
    {
        tracing::warn!(
            attempt_id = %req.attempt_id,
            provider_id = %provider_id,
            "pop-simulator returning injected 503"
        );
        return service_unavailable(&provider_id);
    }

    if let Some(existing) = guard.attempts.get(&req.attempt_id) {
        let is_resuming_3ds = existing.status == "REQUIRES_3DS" && normalized_otp.is_some();
        if !is_resuming_3ds {
            return json_response(
                existing.cached_auth_response.status,
                existing.cached_auth_response.body.clone(),
            );
        }
    }

    if req.amount_minor <= 0 {
        let payload = SimAuthorizeResponse {
            status: "HARD_DECLINED".to_owned(),
            pop_reference: None,
            auth_code: None,
            challenge_url: None,
            pareq: None,
            decline_code: Some("INVALID_AMOUNT".to_owned()),
            raw_code: Some("invalid_amount".to_owned()),
            message: Some("Amount must be strictly positive".to_owned()),
            retryable_on_other_pop: false,
            captured_amount: None,
        };
        let body = serde_json::to_value(payload).unwrap_or_default();
        return json_response(StatusCode::UNPROCESSABLE_ENTITY, body);
    }

    let normalized_pan: String = req.pan.chars().filter(|ch| ch.is_ascii_digit()).collect();

    if !validate_luhn(&normalized_pan) {
        let payload = SimAuthorizeResponse {
            status: "HARD_DECLINED".to_owned(),
            pop_reference: None,
            auth_code: None,
            challenge_url: None,
            pareq: None,
            decline_code: Some("UNKNOWN".to_owned()),
            raw_code: Some("invalid_card_number".to_owned()),
            message: Some("Card number failed Luhn validation".to_owned()),
            retryable_on_other_pop: false,
            captured_amount: None,
        };
        let body = serde_json::to_value(payload).unwrap_or_default();
        return json_response(StatusCode::PAYMENT_REQUIRED, body);
    }

    let pop_reference = guard
        .attempts
        .get(&req.attempt_id)
        .map(|r| r.pop_reference.clone())
        .unwrap_or_else(|| format!("sim_tx_{}", Uuid::now_v7().simple()));

    let is_auto = req.capture_method.eq_ignore_ascii_case("AUTOMATIC");

    if normalized_pan == MAGIC_CARD_TIMEOUT {
        let timeout_body = serde_json::json!({
            "error": "gateway_timeout",
            "message": "Simulated upstream PoP 504 timeout"
        });
        let record = SimAttemptRecord {
            provider_id: provider_id.clone(),
            pop_reference: pop_reference.clone(),
            status: "AUTHORIZED".to_owned(),
            authorized_amount: req.amount_minor,
            captured_amount: 0,
            refunded_amount: 0,
            auth_code: Some("APPR95".to_owned()),
            decline_code: None,
            raw_code: None,
            message: None,
            cached_auth_response: CachedJsonResponse {
                status: StatusCode::GATEWAY_TIMEOUT,
                body: timeout_body.clone(),
            },
        };
        guard
            .pop_ref_to_attempt
            .insert(pop_reference, req.attempt_id.clone());
        guard.attempts.insert(req.attempt_id.clone(), record);
        drop(guard);

        tokio::time::sleep(state.timeout_delay).await;
        tracing::warn!(
            attempt_id = %req.attempt_id,
            provider_id = %provider_id,
            "pop-simulator simulated 504 timeout while recording AUTHORIZED internally"
        );
        return json_response(StatusCode::GATEWAY_TIMEOUT, timeout_body);
    }

    let decision = match normalized_pan.as_str() {
        MAGIC_CARD_APPROVE => {
            approved_decision(&pop_reference, "APPR01", req.amount_minor, is_auto)
        }
        MAGIC_CARD_SOFT_DECLINE_PRIMARY => {
            if provider_id == PROVIDER_PRIMARY {
                let dto = SimAuthorizeResponse {
                    status: "SOFT_DECLINED".to_owned(),
                    pop_reference: Some(pop_reference.clone()),
                    auth_code: None,
                    challenge_url: None,
                    pareq: None,
                    decline_code: Some("ISSUER_UNAVAILABLE".to_owned()),
                    raw_code: Some("issuer_unavailable".to_owned()),
                    message: Some("Issuer host temporarily unavailable on primary PoP".to_owned()),
                    retryable_on_other_pop: true,
                    captured_amount: None,
                };
                AuthDecision {
                    http_status: StatusCode::PAYMENT_REQUIRED,
                    response_dto: dto,
                    record_status: "FAILED".to_owned(),
                    captured_amount: 0,
                    auth_code: None,
                    decline_code: Some("ISSUER_UNAVAILABLE".to_owned()),
                    raw_code: Some("issuer_unavailable".to_owned()),
                    message: Some("Issuer host temporarily unavailable on primary PoP".to_owned()),
                }
            } else {
                approved_decision(&pop_reference, "APPR02", req.amount_minor, is_auto)
            }
        }
        MAGIC_CARD_INSUFFICIENT_FUNDS => hard_declined_decision(
            &pop_reference,
            "INSUFFICIENT_FUNDS",
            "insufficient_funds",
            "Insufficient funds",
        ),
        MAGIC_CARD_FRAUD => hard_declined_decision(
            &pop_reference,
            "SUSPECTED_FRAUD",
            "suspected_fraud",
            "Transaction declined due to suspected fraud",
        ),
        MAGIC_CARD_3DS => match normalized_otp.as_deref() {
            None => {
                let dto = SimAuthorizeResponse {
                    status: "REQUIRES_3DS".to_owned(),
                    pop_reference: Some(pop_reference.clone()),
                    auth_code: None,
                    challenge_url: Some(format!("/sim/3ds/challenge/{pop_reference}")),
                    pareq: Some(format!("creq_{pop_reference}")),
                    decline_code: None,
                    raw_code: None,
                    message: None,
                    retryable_on_other_pop: false,
                    captured_amount: None,
                };
                AuthDecision {
                    http_status: StatusCode::OK,
                    response_dto: dto,
                    record_status: "REQUIRES_3DS".to_owned(),
                    captured_amount: 0,
                    auth_code: None,
                    decline_code: None,
                    raw_code: None,
                    message: None,
                }
            }
            Some("123456") => {
                approved_decision(&pop_reference, "APPR3D", req.amount_minor, is_auto)
            }
            Some(_) => hard_declined_decision(
                &pop_reference,
                "AUTHENTICATION_REQUIRED",
                "authentication_failed",
                "3DS2 challenge OTP verification failed",
            ),
        },
        _ => approved_decision(&pop_reference, "APPR00", req.amount_minor, is_auto),
    };

    let body = serde_json::to_value(&decision.response_dto).unwrap_or_default();
    let record = SimAttemptRecord {
        provider_id: provider_id.clone(),
        pop_reference: pop_reference.clone(),
        status: decision.record_status,
        authorized_amount: req.amount_minor,
        captured_amount: decision.captured_amount,
        refunded_amount: 0,
        auth_code: decision.auth_code,
        decline_code: decision.decline_code,
        raw_code: decision.raw_code,
        message: decision.message,
        cached_auth_response: CachedJsonResponse {
            status: decision.http_status,
            body: body.clone(),
        },
    };

    guard
        .pop_ref_to_attempt
        .insert(pop_reference.clone(), req.attempt_id.clone());
    guard.attempts.insert(req.attempt_id.clone(), record);

    tracing::info!(
        attempt_id = %req.attempt_id,
        provider_id = %provider_id,
        pop_reference = %pop_reference,
        status = %decision.response_dto.status,
        "pop-simulator authorize processed"
    );

    json_response(decision.http_status, body)
}

async fn capture_handler(
    State(state): State<SimulatorState>,
    Json(req): Json<SimCaptureRequest>,
) -> Response {
    let mut guard = state.inner.write().await;

    if let Some(cached) = guard.captures_by_attempt.get(&req.attempt_id) {
        return json_response(cached.status, cached.body.clone());
    }

    let Some(attempt_id) = guard.pop_ref_to_attempt.get(&req.pop_reference).cloned() else {
        let dto = SimCaptureResponse {
            status: "HARD_DECLINED".to_owned(),
            pop_reference: req.pop_reference,
            auth_code: None,
            captured_amount: None,
            decline_code: Some("PROCESSING_ERROR".to_owned()),
            raw_code: Some("not_found".to_owned()),
            message: Some("Authorization reference not found".to_owned()),
        };
        let body = serde_json::to_value(dto).unwrap_or_default();
        return json_response(StatusCode::NOT_FOUND, body);
    };

    let Some(provider_id) = guard
        .attempts
        .get(&attempt_id)
        .map(|rec| rec.provider_id.clone())
    else {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
    };

    if guard
        .fault_injection
        .get(&provider_id)
        .copied()
        .unwrap_or(false)
    {
        return service_unavailable(&provider_id);
    }

    let Some(record) = guard.attempts.get_mut(&attempt_id) else {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
    };

    let (status, dto) = if req.amount_minor <= 0 {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            SimCaptureResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                auth_code: None,
                captured_amount: None,
                decline_code: Some("INVALID_AMOUNT".to_owned()),
                raw_code: Some("invalid_amount".to_owned()),
                message: Some("Capture amount must be positive".to_owned()),
            },
        )
    } else if record.status != "AUTHORIZED" && record.status != "PARTIALLY_CAPTURED" {
        (
            StatusCode::PAYMENT_REQUIRED,
            SimCaptureResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                auth_code: None,
                captured_amount: None,
                decline_code: Some("PROCESSING_ERROR".to_owned()),
                raw_code: Some("invalid_state_for_capture".to_owned()),
                message: Some(format!("Cannot capture from state {}", record.status)),
            },
        )
    } else if record.captured_amount.saturating_add(req.amount_minor) > record.authorized_amount {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            SimCaptureResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                auth_code: None,
                captured_amount: None,
                decline_code: Some("INVALID_AMOUNT".to_owned()),
                raw_code: Some("capture_exceeds_authorized".to_owned()),
                message: Some("Capture exceeds remaining authorized amount".to_owned()),
            },
        )
    } else {
        record.captured_amount = record.captured_amount.saturating_add(req.amount_minor);
        if record.captured_amount == record.authorized_amount {
            record.status = "CAPTURED".to_owned();
        } else {
            record.status = "PARTIALLY_CAPTURED".to_owned();
        }
        (
            StatusCode::OK,
            SimCaptureResponse {
                status: "CAPTURED".to_owned(),
                pop_reference: req.pop_reference,
                auth_code: record.auth_code.clone(),
                captured_amount: Some(record.captured_amount),
                decline_code: None,
                raw_code: None,
                message: None,
            },
        )
    };

    let body = serde_json::to_value(dto).unwrap_or_default();
    guard.captures_by_attempt.insert(
        req.attempt_id,
        CachedJsonResponse {
            status,
            body: body.clone(),
        },
    );

    json_response(status, body)
}

async fn void_handler(
    State(state): State<SimulatorState>,
    Json(req): Json<SimVoidRequest>,
) -> Response {
    let mut guard = state.inner.write().await;

    if let Some(cached) = guard.voids_by_attempt.get(&req.attempt_id) {
        return json_response(cached.status, cached.body.clone());
    }

    let Some(attempt_id) = guard.pop_ref_to_attempt.get(&req.pop_reference).cloned() else {
        let dto = SimVoidResponse {
            status: "HARD_DECLINED".to_owned(),
            pop_reference: req.pop_reference,
            decline_code: Some("PROCESSING_ERROR".to_owned()),
            raw_code: Some("not_found".to_owned()),
            message: Some("Authorization reference not found".to_owned()),
        };
        let body = serde_json::to_value(dto).unwrap_or_default();
        return json_response(StatusCode::NOT_FOUND, body);
    };

    let Some(provider_id) = guard
        .attempts
        .get(&attempt_id)
        .map(|rec| rec.provider_id.clone())
    else {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
    };

    if guard
        .fault_injection
        .get(&provider_id)
        .copied()
        .unwrap_or(false)
    {
        return service_unavailable(&provider_id);
    }

    let Some(record) = guard.attempts.get_mut(&attempt_id) else {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
    };

    let (status, dto) = if record.status != "AUTHORIZED" {
        (
            StatusCode::PAYMENT_REQUIRED,
            SimVoidResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                decline_code: Some("PROCESSING_ERROR".to_owned()),
                raw_code: Some("invalid_state_for_void".to_owned()),
                message: Some(format!("Cannot void from state {}", record.status)),
            },
        )
    } else {
        record.status = "VOIDED".to_owned();
        (
            StatusCode::OK,
            SimVoidResponse {
                status: "VOIDED".to_owned(),
                pop_reference: req.pop_reference,
                decline_code: None,
                raw_code: None,
                message: None,
            },
        )
    };

    let body = serde_json::to_value(dto).unwrap_or_default();
    guard.voids_by_attempt.insert(
        req.attempt_id,
        CachedJsonResponse {
            status,
            body: body.clone(),
        },
    );

    json_response(status, body)
}

async fn refund_handler(
    State(state): State<SimulatorState>,
    Json(req): Json<SimRefundRequest>,
) -> Response {
    let mut guard = state.inner.write().await;

    if let Some(cached) = guard.refunds_by_id.get(&req.refund_id) {
        return json_response(cached.status, cached.body.clone());
    }

    let Some(attempt_id) = guard.pop_ref_to_attempt.get(&req.pop_reference).cloned() else {
        let dto = SimRefundResponse {
            status: "HARD_DECLINED".to_owned(),
            pop_reference: req.pop_reference,
            refunded_amount: None,
            decline_code: Some("PROCESSING_ERROR".to_owned()),
            raw_code: Some("not_found".to_owned()),
            message: Some("Captured transaction reference not found".to_owned()),
        };
        let body = serde_json::to_value(dto).unwrap_or_default();
        return json_response(StatusCode::NOT_FOUND, body);
    };

    let Some(provider_id) = guard
        .attempts
        .get(&attempt_id)
        .map(|rec| rec.provider_id.clone())
    else {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
    };

    if guard
        .fault_injection
        .get(&provider_id)
        .copied()
        .unwrap_or(false)
    {
        return service_unavailable(&provider_id);
    }

    let Some(record) = guard.attempts.get_mut(&attempt_id) else {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
    };

    let (status, dto) = if req.amount_minor <= 0 {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            SimRefundResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                refunded_amount: None,
                decline_code: Some("INVALID_AMOUNT".to_owned()),
                raw_code: Some("invalid_amount".to_owned()),
                message: Some("Refund amount must be positive".to_owned()),
            },
        )
    } else if record.captured_amount == 0 {
        (
            StatusCode::PAYMENT_REQUIRED,
            SimRefundResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                refunded_amount: None,
                decline_code: Some("PROCESSING_ERROR".to_owned()),
                raw_code: Some("not_captured".to_owned()),
                message: Some("Transaction has not been captured".to_owned()),
            },
        )
    } else if record.refunded_amount.saturating_add(req.amount_minor) > record.captured_amount {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            SimRefundResponse {
                status: "HARD_DECLINED".to_owned(),
                pop_reference: req.pop_reference,
                refunded_amount: None,
                decline_code: Some("INVALID_AMOUNT".to_owned()),
                raw_code: Some("refund_exceeds_captured".to_owned()),
                message: Some("Refund exceeds remaining captured amount".to_owned()),
            },
        )
    } else {
        record.refunded_amount = record.refunded_amount.saturating_add(req.amount_minor);
        let refund_ref = format!("sim_re_{}", Uuid::now_v7().simple());
        (
            StatusCode::OK,
            SimRefundResponse {
                status: "REFUNDED".to_owned(),
                pop_reference: refund_ref,
                refunded_amount: Some(record.refunded_amount),
                decline_code: None,
                raw_code: None,
                message: None,
            },
        )
    };

    let body = serde_json::to_value(dto).unwrap_or_default();
    guard.refunds_by_id.insert(
        req.refund_id,
        CachedJsonResponse {
            status,
            body: body.clone(),
        },
    );

    json_response(status, body)
}

async fn inquiry_handler(
    State(state): State<SimulatorState>,
    Path(attempt_id): Path<String>,
) -> Response {
    let guard = state.inner.read().await;

    let Some(record) = guard.attempts.get(&attempt_id) else {
        let dto = SimInquiryResponse {
            status: "NOT_FOUND".to_owned(),
            pop_reference: None,
            auth_code: None,
            captured_amount: None,
            decline_code: Some("PROCESSING_ERROR".to_owned()),
            raw_code: Some("not_found".to_owned()),
            message: Some("Attempt not found upstream".to_owned()),
        };
        let body = serde_json::to_value(dto).unwrap_or_default();
        return json_response(StatusCode::NOT_FOUND, body);
    };

    if guard
        .fault_injection
        .get(&record.provider_id)
        .copied()
        .unwrap_or(false)
    {
        return service_unavailable(&record.provider_id);
    }

    let captured_amount = (record.captured_amount > 0).then_some(record.captured_amount);
    let mapped_status = if record.status == "PARTIALLY_CAPTURED" {
        "CAPTURED".to_owned()
    } else {
        record.status.clone()
    };

    let dto = SimInquiryResponse {
        status: mapped_status,
        pop_reference: Some(record.pop_reference.clone()),
        auth_code: record.auth_code.clone(),
        captured_amount,
        decline_code: record.decline_code.clone(),
        raw_code: record.raw_code.clone(),
        message: record.message.clone(),
    };
    let body = serde_json::to_value(dto).unwrap_or_default();
    json_response(StatusCode::OK, body)
}

async fn get_fault_injection(State(state): State<SimulatorState>) -> Response {
    let guard = state.inner.read().await;
    let payload = FaultInjectionState {
        providers: guard.fault_injection.clone(),
    };
    json_response(
        StatusCode::OK,
        serde_json::to_value(payload).unwrap_or_default(),
    )
}

async fn set_fault_injection(
    State(state): State<SimulatorState>,
    Json(update): Json<FaultInjectionUpdate>,
) -> Response {
    let mut guard = state.inner.write().await;
    guard
        .fault_injection
        .insert(update.provider_id.clone(), update.force_503);
    tracing::info!(
        provider_id = %update.provider_id,
        force_503 = update.force_503,
        "pop-simulator fault injection updated"
    );
    json_response(
        StatusCode::OK,
        serde_json::to_value(update).unwrap_or_default(),
    )
}

async fn post_webhook_sink(
    State(state): State<SimulatorState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut normalized_headers = BTreeMap::new();
    for (name, value) in &headers {
        if let Ok(value_str) = value.to_str() {
            normalized_headers.insert(name.as_str().to_ascii_lowercase(), value_str.to_owned());
        }
    }

    let event_id = normalized_headers.get("x-aegis-event-id").cloned();
    let signature = normalized_headers.get("x-aegis-signature").cloned();
    let raw_body = String::from_utf8_lossy(&body).into_owned();
    let parsed_json = serde_json::from_slice::<serde_json::Value>(&body).ok();
    let received_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned());
    let id = format!("sink_evt_{}", Uuid::now_v7().simple());

    let entry = WebhookSinkEvent {
        id: id.clone(),
        received_at,
        event_id,
        signature,
        headers: normalized_headers,
        raw_body,
        parsed_json,
    };

    let mut guard = state.inner.write().await;
    if guard.webhook_sink.len() >= MAX_WEBHOOK_SINK_EVENTS {
        guard.webhook_sink.pop_front();
    }
    guard.webhook_sink.push_back(entry);

    json_response(
        StatusCode::OK,
        serde_json::json!({
            "received": true,
            "id": id
        }),
    )
}

async fn get_webhook_sink(State(state): State<SimulatorState>) -> Response {
    let guard = state.inner.read().await;
    let events: Vec<WebhookSinkEvent> = guard.webhook_sink.iter().cloned().collect();
    let payload = WebhookSinkListResponse {
        count: events.len(),
        events,
    };
    json_response(
        StatusCode::OK,
        serde_json::to_value(payload).unwrap_or_default(),
    )
}

async fn delete_webhook_sink(State(state): State<SimulatorState>) -> Response {
    let mut guard = state.inner.write().await;
    guard.webhook_sink.clear();
    json_response(StatusCode::OK, serde_json::json!({ "cleared": true }))
}
