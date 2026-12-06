//! HTTP integration tests for `crates/api` covering TC-01..TC-05, E2E checkout, Portal, Admin, and OpenAPI 3.1.

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api::auth::hash_password;
use api::metrics::install_metrics_recorder;
use api::middleware::{RateLimitConfig, RateLimitRule};
use api::{ApiConfig, AppState, DEFAULT_DEMO_MERCHANT_ID, build_router};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use connector_kit::VaultForwardClient;
use domain::ids::{ApiKeyId, MerchantId};
use domain::money::Currency;
use domain::secrets::Redacted;
use pop_simulator::{MAGIC_CARD_APPROVE, MAGIC_CARD_TIMEOUT, SimulatorState, router as sim_router};
use routing::{CircuitBreakerConfig, CircuitBreakerRegistry, PoPRouter, PopRegistry};
use serde_json::{Value, json};
use sqlx::PgPool;
use storage::auth::{NewApiKey, NewUser, UserRole, create_api_key, create_user, sha256_bytes};
use storage::merchants::{MerchantStatus, NewMerchant, create_merchant};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;
use url::Url;
use uuid::Uuid;
use vault_proxy::crypto::SecretBuffer;
use vault_proxy::routes::{
    AppState as VaultAppState, VaultConfig, build_router as build_vault_router,
};

const TEST_VAULT_SERVICE_TOKEN: &str = "DEV_ONLY_test_vault_service_token_api_tests";
const TEST_SESSION_SECRET: &str = "DEV_ONLY_api_test_session_signing_secret_32_bytes_plus";

struct TestApp {
    pool: PgPool,
    app: Router,
    vault_url: Url,
    _vault_handle: JoinHandle<()>,
    _sim_handle: JoinHandle<()>,
}

async fn connect_and_seed_base() -> Result<PgPool, Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://aegis:DEV_ONLY_aegis_pg_password_2026@localhost:5432/aegispay".to_owned()
    });
    let pool = storage::create_pg_pool(&url, 16).await?;

    sqlx::query(
        r#"
        INSERT INTO pop_configs (
            id, provider_id, display_name, priority, supported_currencies, enabled, cost_bps, cost_fixed_minor
        ) VALUES
            (
                md5('seed:pop:pop_sim_primary')::uuid,
                'pop_sim_primary',
                'AegisPay Mock PoP Primary',
                1,
                ARRAY['USD', 'EUR', 'GBP', 'AED', 'KWD', 'JPY']::TEXT[],
                TRUE,
                180,
                10
            ),
            (
                md5('seed:pop:pop_sim_backup')::uuid,
                'pop_sim_backup',
                'AegisPay Mock PoP Backup',
                2,
                ARRAY['USD', 'EUR', 'GBP', 'AED', 'KWD', 'JPY']::TEXT[],
                TRUE,
                195,
                15
            )
        ON CONFLICT (provider_id) DO NOTHING
        "#,
    )
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO merchants (
            id, name, slug, status, default_currency, fee_bps, fee_fixed_minor, auto_failover_enabled
        ) VALUES (
            $1,
            'Acme Global Commerce',
            'acme-global-commerce',
            'ACTIVE',
            'USD',
            250,
            30,
            TRUE
        )
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(DEFAULT_DEMO_MERCHANT_ID.into_uuid())
    .execute(&pool)
    .await?;

    Ok(pool)
}

async fn spawn_test_app(login_limit: u32) -> Result<TestApp, Box<dyn std::error::Error>> {
    let pool = connect_and_seed_base().await?;

    let sim_state = SimulatorState::new(
        Duration::from_millis(10),
        vec!["http://localhost:3000".to_owned()],
    );
    let sim_app = sim_router(sim_state);
    let sim_listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let sim_addr = sim_listener.local_addr()?;
    let sim_url = Url::parse(&format!("http://{sim_addr}"))?;
    let sim_handle = tokio::spawn(async move {
        let _ = axum::serve(sim_listener, sim_app).await;
    });

    let sim_host_port = sim_url
        .port()
        .map_or_else(|| "127.0.0.1".to_owned(), |p| format!("127.0.0.1:{p}"));

    let vault_cfg = VaultConfig {
        master_key: SecretBuffer::new(
            "DEV_ONLY_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        ),
        fingerprint_key: SecretBuffer::new(
            "DEV_ONLY_fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_owned(),
        ),
        service_token: SecretBuffer::new(TEST_VAULT_SERVICE_TOKEN.to_owned()),
        allowed_egress_hosts: sim_host_port,
        web_origin: Some("http://localhost:3000".to_owned()),
        cvv_ttl: Duration::from_secs(300),
    };
    let vault_state = VaultAppState::from_config(&vault_cfg)?;
    let vault_app = build_vault_router(vault_state, Some("http://localhost:3000"))?;
    let vault_listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let vault_addr = vault_listener.local_addr()?;
    let vault_url = Url::parse(&format!("http://{vault_addr}"))?;
    let vault_handle = tokio::spawn(async move {
        let _ = axum::serve(vault_listener, vault_app).await;
    });

    let valkey = match std::env::var("VALKEY_URL") {
        Ok(u) if !u.trim().is_empty() => {
            if let Ok(client) = redis::Client::open(u.trim()) {
                redis::aio::ConnectionManager::new(client).await.ok()
            } else {
                None
            }
        }
        _ => None,
    };

    let test_prefix = format!("aegis:test:{}", Uuid::now_v7());
    let circuit_breakers = Arc::new(
        CircuitBreakerRegistry::new(valkey.clone(), CircuitBreakerConfig::default())
            .with_key_prefix(format!("{test_prefix}:cb")),
    );

    let vault_client = VaultForwardClient::new(vault_url.clone(), TEST_VAULT_SERVICE_TOKEN)?;
    let pop_registry = Arc::new(PopRegistry::from_standard_pops(
        vault_client,
        sim_url.clone(),
        None,
    )?);
    let pop_router = PoPRouter::new(pool.clone(), pop_registry, Arc::clone(&circuit_breakers));

    let config = ApiConfig {
        port: 0,
        web_origin: "http://localhost:3000".to_owned(),
        session_signing_secret: Redacted::new(TEST_SESSION_SECRET.to_owned()),
        cookie_secure: false,
        vault_proxy_url: vault_url.clone(),
        pop_sim_url: sim_url,
        demo_merchant_id: DEFAULT_DEMO_MERCHANT_ID,
        rate_limits: RateLimitConfig {
            key_prefix: format!("{test_prefix}:rl"),
            auth_login: RateLimitRule {
                max_requests: login_limit,
                window: Duration::from_secs(60),
            },
            sandbox_checkout: RateLimitRule {
                max_requests: 50,
                window: Duration::from_secs(60),
            },
            checkout_confirm: RateLimitRule {
                max_requests: 50,
                window: Duration::from_secs(60),
            },
            merchant_m2m: RateLimitRule {
                max_requests: 200,
                window: Duration::from_secs(1),
            },
        },
    };

    let metrics_handle = install_metrics_recorder();
    let state = AppState::new(
        pool.clone(),
        pop_router,
        circuit_breakers,
        valkey,
        &config,
        metrics_handle,
    )?;
    let app = build_router(state);

    Ok(TestApp {
        pool,
        app,
        vault_url,
        _vault_handle: vault_handle,
        _sim_handle: sim_handle,
    })
}

async fn create_merchant_with_api_key(
    pool: &PgPool,
    name: &str,
    status: MerchantStatus,
) -> Result<(MerchantId, String), Box<dyn std::error::Error>> {
    let suffix = Uuid::now_v7();
    let merchant = create_merchant(
        pool,
        &NewMerchant {
            id: None,
            name: name.to_owned(),
            slug: format!("slug-{suffix}"),
            status,
            default_currency: Currency::USD,
            fee_bps: 250,
            fee_fixed_minor: 30,
            auto_failover_enabled: true,
        },
    )
    .await?;

    let raw_key = format!("sk_test_{}", suffix.simple());
    let prefix: String = raw_key.chars().take(16).collect();
    let hash = sha256_bytes(raw_key.as_bytes());
    let _ = create_api_key(
        pool,
        &NewApiKey {
            id: Some(ApiKeyId::new()),
            merchant_id: merchant.id,
            name: "Integration Test Key".to_owned(),
            key_prefix: prefix,
            key_hash: Redacted::new(hash.to_vec()),
            scopes: vec!["payments:read".to_owned(), "payments:write".to_owned()],
        },
    )
    .await?;

    Ok((merchant.id, raw_key))
}

async fn create_portal_or_admin_user(
    pool: &PgPool,
    merchant_id: Option<MerchantId>,
    email: &str,
    password: &str,
    role: UserRole,
) -> Result<(), Box<dyn std::error::Error>> {
    let hash = hash_password(password).map_err(|e| e.detail)?;
    let _ = create_user(
        pool,
        &NewUser {
            id: None,
            merchant_id,
            email: email.to_owned(),
            password_hash: Redacted::new(hash),
            role,
            is_active: true,
        },
    )
    .await?;
    Ok(())
}

async fn send_json(
    app: &Router,
    method: &str,
    uri: &str,
    headers: Vec<(&str, &str)>,
    body: Option<Value>,
) -> Result<(StatusCode, axum::http::HeaderMap, Value), Box<dyn std::error::Error>> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(k, v);
    }
    let req = if let Some(val) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        builder.body(Body::from(serde_json::to_vec(&val)?))?
    } else {
        builder.body(Body::empty())?
    };

    let resp = app.clone().oneshot(req).await?;
    let status = resp.status();
    let resp_headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await?;
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    Ok((status, resp_headers, parsed))
}

fn extract_cookie_pair(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = headers.get(header::SET_COOKIE)?.to_str().ok()?;
    let pair = raw.split(';').next()?.trim();
    Some(pair.to_owned())
}

#[tokio::test]
async fn tc01_rbac_tenant_isolation_and_audit_logs() -> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_test_app(20).await?;
    let (merchant_a, key_a) =
        create_merchant_with_api_key(&harness.pool, "Merchant Alpha", MerchantStatus::Active)
            .await?;
    let (_merchant_b, key_b) =
        create_merchant_with_api_key(&harness.pool, "Merchant Beta", MerchantStatus::Active)
            .await?;
    let (_merchant_s, key_suspended) =
        create_merchant_with_api_key(&harness.pool, "Suspended Corp", MerchantStatus::Suspended)
            .await?;

    let bearer_a = format!("Bearer {key_a}");
    let bearer_b = format!("Bearer {key_b}");
    let bearer_s = format!("Bearer {key_suspended}");

    // Suspended merchant gets 403 MERCHANT_SUSPENDED
    let (status_s, _, body_s) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer_s), ("idempotency-key", "susp-1")],
        Some(json!({ "amount_minor": 1000, "currency": "USD" })),
    )
    .await?;
    assert_eq!(status_s, StatusCode::FORBIDDEN);
    assert_eq!(
        body_s.get("code").and_then(Value::as_str),
        Some("MERCHANT_SUSPENDED")
    );

    // Merchant A creates PaymentIntent
    let (status_create, _, body_create) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![
            ("authorization", &bearer_a),
            ("idempotency-key", "tc01-create"),
        ],
        Some(json!({ "amount_minor": 2500, "currency": "USD" })),
    )
    .await?;
    assert_eq!(status_create, StatusCode::CREATED);
    let intent_id = body_create
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing created intent.id")?;

    // Merchant B cannot read Merchant A's intent -> 404
    let (status_idor, _, _) = send_json(
        &harness.app,
        "GET",
        &format!("/v1/payment_intents/{intent_id}"),
        vec![("authorization", &bearer_b)],
        None,
    )
    .await?;
    assert_eq!(status_idor, StatusCode::NOT_FOUND);

    // Unauthenticated Portal & Admin requests return 401
    let (unauth_portal, _, _) =
        send_json(&harness.app, "GET", "/v1/portal/overview", vec![], None).await?;
    assert_eq!(unauth_portal, StatusCode::UNAUTHORIZED);
    let (unauth_admin, _, _) =
        send_json(&harness.app, "GET", "/v1/admin/merchants", vec![], None).await?;
    assert_eq!(unauth_admin, StatusCode::UNAUTHORIZED);

    // Portal Merchant user login & RBAC
    let merch_email = format!("owner-{}@example.com", Uuid::now_v7());
    create_portal_or_admin_user(
        &harness.pool,
        Some(merchant_a),
        &merch_email,
        "MerchantPass!2026",
        UserRole::MerchantOwner,
    )
    .await?;

    let (login_status, login_headers, _) = send_json(
        &harness.app,
        "POST",
        "/v1/auth/login",
        vec![],
        Some(json!({ "email": merch_email, "password": "MerchantPass!2026" })),
    )
    .await?;
    assert_eq!(login_status, StatusCode::OK);
    let raw_set_cookie = login_headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .ok_or("missing Set-Cookie header")?;
    assert!(raw_set_cookie.contains("HttpOnly"));
    let merchant_cookie = extract_cookie_pair(&login_headers).ok_or("missing session cookie")?;

    let (portal_ok, _, _) = send_json(
        &harness.app,
        "GET",
        "/v1/portal/overview",
        vec![("cookie", &merchant_cookie)],
        None,
    )
    .await?;
    assert_eq!(portal_ok, StatusCode::OK);

    // Merchant user calling /v1/admin/merchants gets 403 Forbidden
    let (admin_forbidden, _, _) = send_json(
        &harness.app,
        "GET",
        "/v1/admin/merchants",
        vec![("cookie", &merchant_cookie)],
        None,
    )
    .await?;
    assert_eq!(admin_forbidden, StatusCode::FORBIDDEN);

    // Super Admin login, /v1/admin/merchants, mutation, and audit_logs check
    let admin_email = format!("admin-{}@aegispay.local", Uuid::now_v7());
    create_portal_or_admin_user(
        &harness.pool,
        None,
        &admin_email,
        "AdminPass!2026",
        UserRole::SuperAdmin,
    )
    .await?;

    let (admin_login_status, admin_login_headers, _) = send_json(
        &harness.app,
        "POST",
        "/v1/auth/login",
        vec![],
        Some(json!({ "email": admin_email, "password": "AdminPass!2026" })),
    )
    .await?;
    assert_eq!(admin_login_status, StatusCode::OK);
    let admin_cookie =
        extract_cookie_pair(&admin_login_headers).ok_or("missing admin session cookie")?;

    let (admin_list_status, _, _) = send_json(
        &harness.app,
        "GET",
        "/v1/admin/merchants",
        vec![("cookie", &admin_cookie)],
        None,
    )
    .await?;
    assert_eq!(admin_list_status, StatusCode::OK);

    let (patch_status, _, _) = send_json(
        &harness.app,
        "PATCH",
        &format!("/v1/admin/merchants/{merchant_a}"),
        vec![("cookie", &admin_cookie)],
        Some(json!({ "fee_bps": 225 })),
    )
    .await?;
    assert_eq!(patch_status, StatusCode::OK);

    let (audit_status, _, audit_body) = send_json(
        &harness.app,
        "GET",
        &format!("/v1/admin/audit-logs?action=merchant.updated&resource_id={merchant_a}"),
        vec![("cookie", &admin_cookie)],
        None,
    )
    .await?;
    assert_eq!(audit_status, StatusCode::OK);
    let logs = audit_body.as_array().ok_or("expected audit logs array")?;
    assert!(!logs.is_empty());

    Ok(())
}

#[tokio::test]
async fn tc02_idempotency_http_contract() -> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_test_app(20).await?;
    let (_merchant, key) =
        create_merchant_with_api_key(&harness.pool, "Idem Corp", MerchantStatus::Active).await?;
    let bearer = format!("Bearer {key}");

    // 1. Missing Idempotency-Key -> 400
    let (missing_status, _, missing_body) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer)],
        Some(json!({ "amount_minor": 5000, "currency": "USD" })),
    )
    .await?;
    assert_eq!(missing_status, StatusCode::BAD_REQUEST);
    assert_eq!(
        missing_body.get("code").and_then(Value::as_str),
        Some("MISSING_IDEMPOTENCY_KEY")
    );
    assert!(
        missing_body
            .get("request_id")
            .and_then(Value::as_str)
            .is_some()
    );

    // 2. First call -> 201
    let idem_key = format!("idem-{}", Uuid::now_v7());
    let payload = json!({ "amount_minor": 5000, "currency": "USD" });
    let (s1, _, b1) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", &idem_key)],
        Some(payload.clone()),
    )
    .await?;
    assert_eq!(s1, StatusCode::CREATED);
    let id_1 = b1
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing intent.id")?;

    // 3. Replay same key + same body -> identical 201 intent ID
    let (s2, _, b2) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", &idem_key)],
        Some(payload),
    )
    .await?;
    assert_eq!(s2, StatusCode::CREATED);
    let id_2 = b2
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing replayed intent.id")?;
    assert_eq!(id_1, id_2);

    // 4. Same key + different amount -> 422
    let (s3, _, b3) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", &idem_key)],
        Some(json!({ "amount_minor": 6000, "currency": "USD" })),
    )
    .await?;
    assert_eq!(s3, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        b3.get("code").and_then(Value::as_str),
        Some("IDEMPOTENCY_PAYLOAD_MISMATCH")
    );

    Ok(())
}

#[tokio::test]
async fn tc03_invalid_input_and_body_limit_rejection() -> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_test_app(20).await?;
    let (_merchant, key) =
        create_merchant_with_api_key(&harness.pool, "Validation Corp", MerchantStatus::Active)
            .await?;
    let bearer = format!("Bearer {key}");

    // Amount 0 -> 422
    let (s_zero, _, _) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", "val-0")],
        Some(json!({ "amount_minor": 0, "currency": "USD" })),
    )
    .await?;
    assert_eq!(s_zero, StatusCode::UNPROCESSABLE_ENTITY);

    // Amount -100 -> 422
    let (s_neg, _, _) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", "val-neg")],
        Some(json!({ "amount_minor": -100, "currency": "USD" })),
    )
    .await?;
    assert_eq!(s_neg, StatusCode::UNPROCESSABLE_ENTITY);

    // Unsupported currency "XXX" -> 422
    let (s_ccy, _, _) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", "val-ccy")],
        Some(json!({ "amount_minor": 1000, "currency": "XXX" })),
    )
    .await?;
    assert_eq!(s_ccy, StatusCode::UNPROCESSABLE_ENTITY);

    // Oversized body > 64 KB -> 413
    let huge_desc = "x".repeat(70 * 1024);
    let (s_huge, _, body_huge) = send_json(
        &harness.app,
        "POST",
        "/v1/payment_intents",
        vec![("authorization", &bearer), ("idempotency-key", "val-huge")],
        Some(json!({
            "amount_minor": 1000,
            "currency": "USD",
            "description": huge_desc,
        })),
    )
    .await?;
    assert_eq!(s_huge, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        body_huge.get("code").and_then(Value::as_str),
        Some("PAYLOAD_TOO_LARGE")
    );

    Ok(())
}

#[tokio::test]
async fn tc04_rate_limiter_enforces_429_with_retry_after() -> Result<(), Box<dyn std::error::Error>>
{
    let harness = spawn_test_app(3).await?;
    let test_ip = format!(
        "198.51.100.{}",
        Uuid::now_v7().as_bytes().first().copied().unwrap_or(42)
    );

    for _ in 0..3 {
        let (status, _, _) = send_json(
            &harness.app,
            "POST",
            "/v1/auth/login",
            vec![("x-forwarded-for", &test_ip)],
            Some(json!({ "email": "nobody@aegispay.local", "password": "wrongpassword" })),
        )
        .await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let (limited_status, limited_headers, limited_body) = send_json(
        &harness.app,
        "POST",
        "/v1/auth/login",
        vec![("x-forwarded-for", &test_ip)],
        Some(json!({ "email": "nobody@aegispay.local", "password": "wrongpassword" })),
    )
    .await?;
    assert_eq!(limited_status, StatusCode::TOO_MANY_REQUESTS);
    assert!(limited_headers.contains_key(header::RETRY_AFTER));
    assert_eq!(
        limited_body.get("code").and_then(Value::as_str),
        Some("RATE_LIMIT_EXCEEDED")
    );

    Ok(())
}

#[derive(Clone, Default)]
struct SharedLogBuffer {
    buf: Arc<Mutex<Vec<u8>>>,
}

struct BufWriter(Arc<Mutex<Vec<u8>>>);

impl Write for BufWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut guard) = self.0.lock() {
            guard.extend_from_slice(data);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for SharedLogBuffer {
    type Writer = BufWriter;

    fn make_writer(&'a self) -> Self::Writer {
        BufWriter(Arc::clone(&self.buf))
    }
}

#[tokio::test]
async fn tc05_authorization_header_redacted_from_tracing_logs()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_test_app(20).await?;
    let log_buf = SharedLogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log_buf.clone())
        .with_max_level(tracing::Level::DEBUG)
        .json()
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let secret_token = "sk_test_super_secret_redaction_sentinel_99999";
    let secret_cookie = "aegis_session=super_secret_cookie_sentinel_88888";
    let auth_header = format!("Bearer {secret_token}");

    let (status, _, _) = send_json(
        &harness.app,
        "GET",
        "/v1/payment_intents",
        vec![("authorization", &auth_header), ("cookie", secret_cookie)],
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let captured = {
        let guard = log_buf.buf.lock().map_err(|_| "log lock poisoned")?;
        String::from_utf8_lossy(&guard).into_owned()
    };
    assert!(captured.contains("http_request"));
    assert!(captured.contains("request completed"));
    assert!(!captured.contains(secret_token));
    assert!(!captured.contains("super_secret_cookie_sentinel_88888"));

    Ok(())
}

#[tokio::test]
async fn e2e_checkout_sandbox_recon_openapi_and_metrics() -> Result<(), Box<dyn std::error::Error>>
{
    let harness = spawn_test_app(20).await?;

    // Ops & OpenAPI checks
    let (hz, _, _) = send_json(&harness.app, "GET", "/healthz", vec![], None).await?;
    assert_eq!(hz, StatusCode::OK);

    let (rz, _, rz_body) = send_json(&harness.app, "GET", "/readyz", vec![], None).await?;
    assert_eq!(rz, StatusCode::OK);
    assert_eq!(rz_body.get("status").and_then(Value::as_str), Some("ready"));

    let (st, _, st_body) =
        send_json(&harness.app, "GET", "/v1/public/status", vec![], None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        st_body.get("overall_status").and_then(Value::as_str),
        Some("healthy")
    );

    let (oa_status, _, oa_body) =
        send_json(&harness.app, "GET", "/openapi.json", vec![], None).await?;
    assert_eq!(oa_status, StatusCode::OK);
    assert!(
        oa_body
            .get("openapi")
            .and_then(Value::as_str)
            .is_some_and(|v| v.starts_with("3.1"))
    );
    assert!(
        oa_body
            .get("paths")
            .and_then(Value::as_object)
            .is_some_and(|p| p.contains_key("/v1/payment_intents"))
    );

    let (docs_status, _, docs_body) = send_json(&harness.app, "GET", "/docs", vec![], None).await?;
    assert_eq!(docs_status, StatusCode::OK);
    assert!(docs_body.as_str().is_some_and(|h| h.contains("scalar")));

    // One-click public sandbox checkout
    let (sb_status, _, sb_body) = send_json(
        &harness.app,
        "POST",
        "/v1/public/sandbox/checkout",
        vec![],
        Some(json!({ "amount_minor": 4200, "currency": "USD" })),
    )
    .await?;
    assert_eq!(sb_status, StatusCode::CREATED);
    let sb_intent_id = sb_body
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing sandbox intent id")?;
    let client_secret = sb_body
        .get("client_secret")
        .and_then(Value::as_str)
        .ok_or("missing sandbox client_secret")?;

    let (co_status, _, co_body) = send_json(
        &harness.app,
        "GET",
        &format!("/v1/checkout/{sb_intent_id}?client_secret={client_secret}"),
        vec![],
        None,
    )
    .await?;
    assert_eq!(co_status, StatusCode::OK);
    assert_eq!(
        co_body.get("merchant_name").and_then(Value::as_str),
        Some("Acme Global Commerce")
    );

    // Tokenize via live vault-proxy
    let http = reqwest::Client::new();
    let tok_resp: Value = http
        .post(harness.vault_url.join("/vault/v1/tokens")?)
        .json(&json!({
            "pan": MAGIC_CARD_APPROVE,
            "cvv": "123",
            "exp_month": 12,
            "exp_year": 2030
        }))
        .send()
        .await?
        .json()
        .await?;
    let token_id = tok_resp
        .get("token_id")
        .and_then(Value::as_str)
        .ok_or("missing vault token_id")?;

    // Confirm checkout -> 200 CAPTURED
    let e2e_confirm_key = format!("e2e-confirm-{}", Uuid::now_v7());
    let (conf_status, _, conf_body) = send_json(
        &harness.app,
        "POST",
        &format!("/v1/payment_intents/{sb_intent_id}/confirm"),
        vec![("idempotency-key", e2e_confirm_key.as_str())],
        Some(json!({
            "client_secret": client_secret,
            "token_id": token_id,
            "bin": tok_resp.get("bin"),
            "last4": tok_resp.get("last4"),
            "brand": tok_resp.get("brand"),
            "exp_month": 12,
            "exp_year": 2030
        })),
    )
    .await?;
    assert_eq!(conf_status, StatusCode::OK);
    assert_eq!(
        conf_body
            .get("intent")
            .and_then(|v| v.get("status"))
            .and_then(Value::as_str),
        Some("CAPTURED")
    );

    // Timeout card -> 202 UNKNOWN_PENDING_RECON, then Admin /inquire resolves it
    let (sb2_status, _, sb2_body) = send_json(
        &harness.app,
        "POST",
        "/v1/public/sandbox/checkout",
        vec![],
        Some(json!({ "amount_minor": 1900, "currency": "USD" })),
    )
    .await?;
    assert_eq!(sb2_status, StatusCode::CREATED);
    let sb2_id = sb2_body
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing sb2 id")?;
    let sb2_secret = sb2_body
        .get("client_secret")
        .and_then(Value::as_str)
        .ok_or("missing sb2 secret")?;

    let tok_timeout: Value = http
        .post(harness.vault_url.join("/vault/v1/tokens")?)
        .json(&json!({
            "pan": MAGIC_CARD_TIMEOUT,
            "cvv": "999",
            "exp_month": 12,
            "exp_year": 2030
        }))
        .send()
        .await?
        .json()
        .await?;

    let (conf2_status, _, conf2_body) = send_json(
        &harness.app,
        "POST",
        &format!("/v1/payment_intents/{sb2_id}/confirm"),
        vec![],
        Some(json!({
            "client_secret": sb2_secret,
            "token_id": tok_timeout.get("token_id"),
            "bin": tok_timeout.get("bin"),
            "last4": tok_timeout.get("last4"),
            "brand": tok_timeout.get("brand"),
            "exp_month": 12,
            "exp_year": 2030
        })),
    )
    .await?;
    assert_eq!(conf2_status, StatusCode::ACCEPTED);
    assert_eq!(
        conf2_body
            .get("intent")
            .and_then(|v| v.get("status"))
            .and_then(Value::as_str),
        Some("UNKNOWN_PENDING_RECON")
    );

    // Admin login & inquiry resolution + trial balance check
    let admin_email = format!("recon-admin-{}@aegispay.local", Uuid::now_v7());
    create_portal_or_admin_user(
        &harness.pool,
        None,
        &admin_email,
        "ReconAdmin!2026",
        UserRole::SuperAdmin,
    )
    .await?;
    let (_, admin_hdrs, _) = send_json(
        &harness.app,
        "POST",
        "/v1/auth/login",
        vec![],
        Some(json!({ "email": admin_email, "password": "ReconAdmin!2026" })),
    )
    .await?;
    let admin_cookie = extract_cookie_pair(&admin_hdrs).ok_or("missing admin cookie")?;

    let (inq_status, _, inq_body) = send_json(
        &harness.app,
        "POST",
        &format!("/v1/admin/recon/{sb2_id}/inquire"),
        vec![("cookie", &admin_cookie)],
        None,
    )
    .await?;
    assert_eq!(inq_status, StatusCode::OK);
    assert_eq!(
        inq_body.get("status").and_then(Value::as_str),
        Some("AUTHORIZED")
    );

    // Portal user creates API key, captures/refunds via M2M, exports CSV, and Admin verifies trial balance
    let portal_email = format!("e2e-portal-{}@acme.local", Uuid::now_v7());
    create_portal_or_admin_user(
        &harness.pool,
        Some(DEFAULT_DEMO_MERCHANT_ID),
        &portal_email,
        "PortalDev!2026",
        UserRole::MerchantOwner,
    )
    .await?;
    let (_, portal_hdrs, _) = send_json(
        &harness.app,
        "POST",
        "/v1/auth/login",
        vec![],
        Some(json!({ "email": portal_email, "password": "PortalDev!2026" })),
    )
    .await?;
    let portal_cookie = extract_cookie_pair(&portal_hdrs).ok_or("missing portal cookie")?;

    let (ak_status, _, ak_body) = send_json(
        &harness.app,
        "POST",
        "/v1/portal/api-keys",
        vec![("cookie", &portal_cookie)],
        Some(json!({ "name": "E2E M2M Key" })),
    )
    .await?;
    assert_eq!(ak_status, StatusCode::CREATED);
    let raw_api_key = ak_body
        .get("plaintext_secret")
        .and_then(Value::as_str)
        .ok_or("missing plaintext_secret")?;
    let bearer_demo = format!("Bearer {raw_api_key}");

    let e2e_cap_key = format!("e2e-cap-{}", Uuid::now_v7());
    let (cap_status, _, cap_body) = send_json(
        &harness.app,
        "POST",
        &format!("/v1/payment_intents/{sb2_id}/capture"),
        vec![
            ("authorization", &bearer_demo),
            ("idempotency-key", e2e_cap_key.as_str()),
        ],
        Some(json!({})),
    )
    .await?;
    assert_eq!(cap_status, StatusCode::OK);
    assert_eq!(
        cap_body.get("status").and_then(Value::as_str),
        Some("CAPTURED")
    );

    let e2e_ref_key = format!("e2e-ref-{}", Uuid::now_v7());
    let (ref_status, _, ref_body) = send_json(
        &harness.app,
        "POST",
        "/v1/refunds",
        vec![
            ("authorization", &bearer_demo),
            ("idempotency-key", e2e_ref_key.as_str()),
        ],
        Some(json!({
            "payment_intent_id": sb_intent_id,
            "amount_minor": 1000,
            "reason": "partial customer refund"
        })),
    )
    .await?;
    assert_eq!(ref_status, StatusCode::CREATED);
    assert_eq!(
        ref_body
            .get("intent")
            .and_then(|v| v.get("status"))
            .and_then(Value::as_str),
        Some("PARTIALLY_REFUNDED")
    );

    let (csv_status, csv_hdrs, csv_body) = send_json(
        &harness.app,
        "GET",
        "/v1/portal/ledger/export.csv",
        vec![("cookie", &portal_cookie)],
        None,
    )
    .await?;
    assert_eq!(csv_status, StatusCode::OK);
    assert!(
        csv_hdrs
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/csv"))
    );
    assert!(
        csv_body
            .as_str()
            .is_some_and(|txt| txt.contains("entry_id,journal_id"))
    );

    let (tb_status, _, tb_body) = send_json(
        &harness.app,
        "GET",
        "/v1/admin/ledger/trial-balance",
        vec![("cookie", &admin_cookie)],
        None,
    )
    .await?;
    assert_eq!(tb_status, StatusCode::OK);
    assert_eq!(
        tb_body.get("is_balanced").and_then(Value::as_bool),
        Some(true)
    );

    // Prometheus metrics
    let (met_status, _, met_body) =
        send_json(&harness.app, "GET", "/metrics", vec![], None).await?;
    assert_eq!(met_status, StatusCode::OK);
    assert!(
        met_body
            .as_str()
            .is_some_and(|txt| txt.contains("aegis_http_requests_total"))
    );

    Ok(())
}
