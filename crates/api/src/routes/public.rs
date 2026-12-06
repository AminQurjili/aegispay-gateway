//! Public, health/readiness, OpenAPI 3.1, and sandbox demo endpoints.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::{Duration, Instant};

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use domain::intent::CaptureMethod;
use domain::money::{Currency, PositiveMinorUnits};
use pop_simulator::FaultInjectionState;
use routing::{CircuitState, CreateIntentInput};
use time::OffsetDateTime;
use utoipa::OpenApi;
use utoipa_scalar::Scalar;

use crate::AppState;
use crate::dto::{
    CreatePaymentIntentResponse, HealthResponse, PaymentIntentDto, ReadyResponse,
    SandboxCheckoutRequest, ServiceHealthItem, SystemStatusResponse,
};
use crate::errors::ApiError;
use crate::idempotency::OptionalApiJson;
use crate::middleware::ClientIp;
use crate::routes::ApiDoc;

/// `GET /healthz` — fast liveness probe.
#[utoipa::path(
    get,
    path = "/healthz",
    tag = "Ops",
    responses(
        (status = 200, description = "API server is alive", body = HealthResponse)
    )
)]
pub async fn healthz() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_owned(),
        service: "api".to_owned(),
    })
}

/// `GET /readyz` — verifies PostgreSQL, Valkey, Vault Proxy, and PoP Simulator connectivity.
#[utoipa::path(
    get,
    path = "/readyz",
    tag = "Ops",
    responses(
        (status = 200, description = "All dependencies ready", body = ReadyResponse),
        (status = 503, description = "One or more dependencies unavailable", body = ReadyResponse)
    )
)]
pub async fn readyz(State(state): State<AppState>) -> Response {
    let mut checks = Vec::with_capacity(4);
    let mut all_ready = true;

    let pg_check = check_postgres(&state).await;
    if pg_check.status == "down" {
        all_ready = false;
    }
    checks.push(pg_check);

    let valkey_check = check_valkey(&state).await;
    if valkey_check.status == "down" {
        all_ready = false;
    }
    checks.push(valkey_check);

    let vault_check =
        check_http_health(&state.http_client, "vault_proxy", &state.vault_proxy_url).await;
    if vault_check.status == "down" {
        all_ready = false;
    }
    checks.push(vault_check);

    let pop_check =
        check_http_health(&state.http_client, "pop_simulator", &state.pop_sim_url).await;
    if pop_check.status == "down" {
        all_ready = false;
    }
    checks.push(pop_check);

    let status_code = if all_ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let status = if all_ready {
        "ready".to_owned()
    } else {
        "not_ready".to_owned()
    };

    (status_code, Json(ReadyResponse { status, checks })).into_response()
}

/// `GET /v1/public/status` — returns component health and measured latencies.
#[utoipa::path(
    get,
    path = "/v1/public/status",
    tag = "Public",
    responses(
        (status = 200, description = "System component health and latencies", body = SystemStatusResponse)
    )
)]
pub async fn public_status(State(state): State<AppState>) -> Json<SystemStatusResponse> {
    let mut services = Vec::with_capacity(6);

    services.push(ServiceHealthItem {
        name: "api".to_owned(),
        status: "healthy".to_owned(),
        latency_ms: Some(0),
        detail: None,
    });
    services.push(check_postgres(&state).await);
    services.push(check_valkey(&state).await);
    services
        .push(check_http_health(&state.http_client, "vault_proxy", &state.vault_proxy_url).await);

    let pop_base = check_http_health(&state.http_client, "pop_simulator", &state.pop_sim_url).await;
    let fault_map = fetch_fault_injection_map(&state).await;

    for provider_id in [
        pop_simulator::PROVIDER_PRIMARY,
        pop_simulator::PROVIDER_BACKUP,
    ] {
        let cb = state.circuit_breakers.status(provider_id).await;
        let forced_503 = fault_map.get(provider_id).copied().unwrap_or(false);
        let (status, detail) = if pop_base.status == "down" {
            ("down".to_owned(), pop_base.detail.clone())
        } else if cb.state == CircuitState::Open || forced_503 {
            (
                "degraded".to_owned(),
                Some(if forced_503 {
                    "fault injection active (HTTP 503)".to_owned()
                } else {
                    "circuit breaker OPEN".to_owned()
                }),
            )
        } else if cb.state == CircuitState::HalfOpen {
            (
                "degraded".to_owned(),
                Some("circuit breaker HALF_OPEN".to_owned()),
            )
        } else {
            ("healthy".to_owned(), None)
        };

        services.push(ServiceHealthItem {
            name: provider_id.to_owned(),
            status,
            latency_ms: pop_base.latency_ms,
            detail,
        });
    }

    let overall_status = if services.iter().any(|s| s.status == "down") {
        "down".to_owned()
    } else if services.iter().any(|s| s.status == "degraded") {
        "degraded".to_owned()
    } else {
        "healthy".to_owned()
    };

    Json(SystemStatusResponse {
        overall_status,
        checked_at: OffsetDateTime::now_utc(),
        services,
    })
}

/// `POST /v1/public/sandbox/checkout` — creates a one-click sandbox PaymentIntent for the Demo Merchant.
#[utoipa::path(
    post,
    path = "/v1/public/sandbox/checkout",
    tag = "Public",
    request_body = SandboxCheckoutRequest,
    responses(
        (status = 201, description = "Sandbox PaymentIntent created", body = CreatePaymentIntentResponse),
        (status = 422, description = "Validation error", body = crate::errors::ProblemDetails),
        (status = 429, description = "Rate limit exceeded", body = crate::errors::ProblemDetails)
    )
)]
pub async fn public_sandbox_checkout(
    State(state): State<AppState>,
    ClientIp(client_ip): ClientIp,
    OptionalApiJson { value: req, .. }: OptionalApiJson<SandboxCheckoutRequest>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .rate_limiter
        .check(
            "sandbox_checkout",
            &client_ip,
            state.rate_limiter.config().sandbox_checkout,
        )
        .await?;

    let amount_minor = req.amount_minor.unwrap_or(4_200);
    let amount = PositiveMinorUnits::new(amount_minor)?;

    let currency_raw = req.currency.as_deref().unwrap_or("USD");
    let currency = Currency::from_str(currency_raw.trim())?;

    let capture_raw = req
        .capture_method
        .as_deref()
        .or(req.capture_mode.as_deref())
        .unwrap_or("AUTOMATIC");
    let capture_method = CaptureMethod::from_str(capture_raw.trim())?;

    let created = state
        .payment_service
        .create_intent(CreateIntentInput {
            merchant_id: state.demo_merchant_id,
            amount,
            currency,
            capture_method,
            customer_email: req.customer_email,
            description: Some(
                req.description
                    .unwrap_or_else(|| "AegisPay Sandbox Demo Order".to_owned()),
            ),
            metadata: serde_json::json!({ "source": "public_sandbox" }),
            expires_in_seconds: Some(3_600),
        })
        .await?;

    let checkout_url = format!(
        "/pay/{}?secret={}",
        created.intent.id,
        created.client_secret()
    );
    let secret = created.client_secret().to_owned();
    let intent_dto = PaymentIntentDto::from(created.intent);

    Ok((
        StatusCode::CREATED,
        Json(CreatePaymentIntentResponse {
            intent: intent_dto,
            client_secret: secret,
            checkout_url,
        }),
    ))
}

/// `GET /openapi.json` — serves the OpenAPI 3.1 specification.
pub async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

/// `GET /docs` — serves interactive Scalar API documentation.
pub async fn docs_html() -> Html<String> {
    Html(Scalar::new(ApiDoc::openapi()).to_html())
}

async fn check_postgres(state: &AppState) -> ServiceHealthItem {
    let started = Instant::now();
    match storage::pops::list_all_pops(&state.pool).await {
        Ok(_) => ServiceHealthItem {
            name: "postgres".to_owned(),
            status: "healthy".to_owned(),
            latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
            detail: None,
        },
        Err(err) => {
            tracing::warn!(error = %err, "postgres readiness check failed");
            ServiceHealthItem {
                name: "postgres".to_owned(),
                status: "down".to_owned(),
                latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
                detail: Some("postgres query failed".to_owned()),
            }
        }
    }
}

async fn check_valkey(state: &AppState) -> ServiceHealthItem {
    let Some(manager) = &state.valkey else {
        return ServiceHealthItem {
            name: "valkey".to_owned(),
            status: "degraded".to_owned(),
            latency_ms: None,
            detail: Some("in-memory fallback active (VALKEY_URL not connected)".to_owned()),
        };
    };

    let started = Instant::now();
    let mut conn = manager.clone();
    let ping_res: Result<String, redis::RedisError> = tokio::time::timeout(
        Duration::from_secs(2),
        redis::cmd("PING").query_async(&mut conn),
    )
    .await
    .unwrap_or_else(|_| {
        Err(redis::RedisError::from((
            redis::ErrorKind::Io,
            "valkey ping timed out",
        )))
    });

    let latency_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    match ping_res {
        Ok(_) => ServiceHealthItem {
            name: "valkey".to_owned(),
            status: "healthy".to_owned(),
            latency_ms,
            detail: None,
        },
        Err(err) => {
            tracing::warn!(error = %err, "valkey readiness check failed");
            ServiceHealthItem {
                name: "valkey".to_owned(),
                status: "down".to_owned(),
                latency_ms,
                detail: Some("valkey ping failed".to_owned()),
            }
        }
    }
}

async fn check_http_health(
    client: &reqwest::Client,
    name: &str,
    base_url: &url::Url,
) -> ServiceHealthItem {
    let started = Instant::now();
    let Ok(health_url) = base_url.join("/healthz") else {
        return ServiceHealthItem {
            name: name.to_owned(),
            status: "down".to_owned(),
            latency_ms: None,
            detail: Some("invalid service URL".to_owned()),
        };
    };

    match client
        .get(health_url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => ServiceHealthItem {
            name: name.to_owned(),
            status: "healthy".to_owned(),
            latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
            detail: None,
        },
        Ok(resp) => ServiceHealthItem {
            name: name.to_owned(),
            status: "down".to_owned(),
            latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
            detail: Some(format!("HTTP {}", resp.status().as_u16())),
        },
        Err(_) => ServiceHealthItem {
            name: name.to_owned(),
            status: "down".to_owned(),
            latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
            detail: Some("connection failed".to_owned()),
        },
    }
}

async fn fetch_fault_injection_map(state: &AppState) -> BTreeMap<String, bool> {
    let Ok(url) = state.pop_sim_url.join("/sim/v1/admin/fault-injection") else {
        return BTreeMap::new();
    };
    let Ok(resp) = state
        .http_client
        .get(url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    else {
        return BTreeMap::new();
    };
    if !resp.status().is_success() {
        return BTreeMap::new();
    }
    resp.json::<FaultInjectionState>()
        .await
        .map_or_else(|_| BTreeMap::new(), |s| s.providers)
}
