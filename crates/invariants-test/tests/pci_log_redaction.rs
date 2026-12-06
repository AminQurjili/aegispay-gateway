//! PCI DSS v4.0.1 PAN/CVV DLP test across in-memory `tracing` logs and core PostgreSQL tables.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use domain::money::Currency;
use invariants_test::{
    EphemeralPostgresDb, LogCaptureLayer, build_test_api_router, create_merchant_with_api_key,
    scan_sensitive_card_leaks, spawn_vault_proxy,
};
use pop_simulator::{SimulatorState, router as sim_router};
use serde_json::{Value, json};
use sqlx::Row;
use storage::audit::{AuditEntry, append_audit_log};
use tokio::net::TcpListener;
use tower::ServiceExt;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use url::Url;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use workers::{build_webhook_http_client, run_webhook_tick};

const TEST_PANS: [&str; 2] = ["4532015112830366", "4242424242424242"];
const TEST_CVVS: [&str; 2] = ["739", "842"];

async fn send_json(
    app: &Router,
    method_name: &str,
    uri: &str,
    headers: Vec<(&str, &str)>,
    body: Option<Value>,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    let mut builder = Request::builder().method(method_name).uri(uri);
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
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await?;
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    Ok((status, parsed))
}

struct CardInput<'a> {
    pan: &'a str,
    cvv: &'a str,
    exp_month: u8,
    exp_year: u16,
}

async fn tokenize_and_confirm(
    http: &reqwest::Client,
    vault_url: &Url,
    app: &Router,
    bearer: &str,
    card: CardInput<'_>,
) -> Result<String, Box<dyn std::error::Error>> {
    let tok_resp: Value = http
        .post(vault_url.join("/vault/v1/tokens")?)
        .json(&json!({
            "pan": card.pan,
            "cvv": card.cvv,
            "exp_month": card.exp_month,
            "exp_year": card.exp_year
        }))
        .send()
        .await?
        .json()
        .await?;

    let token_id = tok_resp
        .get("token_id")
        .and_then(Value::as_str)
        .ok_or("missing vault token_id")?
        .to_owned();

    let (create_status, create_body) = send_json(
        app,
        "POST",
        "/v1/payment_intents",
        vec![
            ("authorization", bearer),
            ("idempotency-key", &format!("pci-create-{}", Uuid::now_v7())),
        ],
        Some(json!({
            "amount_minor": 4_500,
            "currency": "USD",
            "capture_method": "AUTOMATIC",
            "customer_email": "cardholder@example.com",
            "description": "PCI DLP audit payment"
        })),
    )
    .await?;
    assert_eq!(create_status, StatusCode::CREATED);

    let intent_id = create_body
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing created intent.id")?
        .to_owned();
    let client_secret = create_body
        .get("client_secret")
        .and_then(Value::as_str)
        .ok_or("missing created client_secret")?;

    let (conf_status, conf_body) = send_json(
        app,
        "POST",
        &format!("/v1/payment_intents/{intent_id}/confirm"),
        vec![("idempotency-key", &format!("pci-conf-{}", Uuid::now_v7()))],
        Some(json!({
            "client_secret": client_secret,
            "token_id": token_id,
            "bin": tok_resp.get("bin"),
            "last4": tok_resp.get("last4"),
            "brand": tok_resp.get("brand"),
            "exp_month": card.exp_month,
            "exp_year": card.exp_year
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

    Ok(intent_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pci_dss_zero_pan_or_cvv_leak_in_logs_and_core_database()
-> Result<(), Box<dyn std::error::Error>> {
    let capture_layer = LogCaptureLayer::new();
    let subscriber = tracing_subscriber::registry()
        .with(LevelFilter::DEBUG)
        .with(capture_layer.clone());
    tracing::subscriber::set_global_default(subscriber)?;

    let ephemeral = EphemeralPostgresDb::create_and_migrate().await?;
    let pool = ephemeral.pool().clone();

    // Boot pop-simulator on an ephemeral loopback port
    let sim_state = SimulatorState::new(
        Duration::from_millis(5),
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
    let (vault_url, vault_handle) = spawn_vault_proxy(sim_host_port).await?;
    let app = build_test_api_router(pool.clone(), vault_url.clone(), sim_url)?;

    let (merchant_id, api_key) =
        create_merchant_with_api_key(&pool, "PCI Audit Merchant", Currency::USD, 250, 30).await?;
    let bearer = format!("Bearer {api_key}");

    // WireMock webhook sink to exercise workers::run_webhook_tick
    let webhook_sink = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/webhook-sink"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "received": true })))
        .expect(3..)
        .mount(&webhook_sink)
        .await;

    let webhook_url = format!("{}/webhook-sink", webhook_sink.uri());
    let (wh_status, _) = send_json(
        &app,
        "POST",
        "/v1/webhooks/endpoints",
        vec![("authorization", bearer.as_str())],
        Some(json!({
            "url": webhook_url,
            "enabled_events": ["*"]
        })),
    )
    .await?;
    assert_eq!(wh_status, StatusCode::CREATED);

    // Record an audit_logs entry so audit_logs table is populated and scanned
    append_audit_log(
        &pool,
        &AuditEntry {
            actor_user_id: None,
            actor_role: "SYSTEM".to_owned(),
            actor_ip: Some("127.0.0.1".to_owned()),
            actor_user_agent: Some("invariants-test".to_owned()),
            action: "pci_audit.started".to_owned(),
            resource_type: "merchant".to_owned(),
            resource_id: Some(merchant_id.to_string()),
            diff: json!({ "pci_scope": "isolated" }),
        },
    )
    .await?;

    let http = reqwest::Client::new();

    // Card 1: 4532015112830366 / CVV 739 -> tokenize -> create -> confirm -> partial refund
    let intent_1_id = tokenize_and_confirm(
        &http,
        &vault_url,
        &app,
        &bearer,
        CardInput {
            pan: "4532015112830366",
            cvv: "739",
            exp_month: 12,
            exp_year: 2030,
        },
    )
    .await?;

    let (ref_status, _) = send_json(
        &app,
        "POST",
        "/v1/refunds",
        vec![
            ("authorization", bearer.as_str()),
            ("idempotency-key", &format!("pci-refund-{}", Uuid::now_v7())),
        ],
        Some(json!({
            "payment_intent_id": intent_1_id,
            "amount_minor": 1_000,
            "reason": "PCI audit partial refund"
        })),
    )
    .await?;
    assert_eq!(ref_status, StatusCode::CREATED);

    // Card 2: 4242424242424242 / CVV 842 -> tokenize -> create -> confirm
    let _intent_2_id = tokenize_and_confirm(
        &http,
        &vault_url,
        &app,
        &bearer,
        CardInput {
            pan: "4242424242424242",
            cvv: "842",
            exp_month: 11,
            exp_year: 2031,
        },
    )
    .await?;

    // Dispatch all outbox webhook events via workers
    let webhook_client = build_webhook_http_client()?;
    let dispatched = run_webhook_tick(&pool, &webhook_client, true).await?;
    assert!(
        dispatched >= 3,
        "expected >= 3 outbox webhook events dispatched, got {dispatched}"
    );
    webhook_sink.verify().await;

    // -------------------------------------------------------------------------
    // 1. Scan EVERY captured tracing line across vault-proxy, api, routing, workers
    // -------------------------------------------------------------------------
    let captured_logs = capture_layer.snapshot()?;
    assert!(
        !captured_logs.is_empty(),
        "expected tracing capture layer to record events"
    );
    assert!(
        captured_logs.iter().any(|l| l.contains("vault_proxy")),
        "expected tracing events from vault_proxy"
    );
    assert!(
        captured_logs
            .iter()
            .any(|l| l.contains("routing") || l.contains("pop_simulator") || l.contains("api")),
        "expected tracing events from api/routing"
    );
    assert!(
        captured_logs.iter().any(|l| l.contains("workers")),
        "expected tracing events from workers"
    );

    for (idx, line) in captured_logs.iter().enumerate() {
        let leaks = scan_sensitive_card_leaks(line, &TEST_PANS, &TEST_CVVS);
        assert!(
            leaks.is_empty(),
            "PCI log leak detected at line {idx}: {leaks:?}\nline={line}"
        );
    }

    // -------------------------------------------------------------------------
    // 2. Scan EVERY row of core PostgreSQL tables serialized to JSON
    // -------------------------------------------------------------------------
    let core_tables: [(&str, &str); 8] = [
        (
            "payment_intents",
            "SELECT row_to_json(t)::text AS row_json FROM payment_intents t",
        ),
        (
            "payment_attempts",
            "SELECT row_to_json(t)::text AS row_json FROM payment_attempts t",
        ),
        (
            "refunds",
            "SELECT row_to_json(t)::text AS row_json FROM refunds t",
        ),
        (
            "idempotency_keys",
            "SELECT row_to_json(t)::text AS row_json FROM idempotency_keys t",
        ),
        (
            "ledger_journals",
            "SELECT row_to_json(t)::text AS row_json FROM ledger_journals t",
        ),
        (
            "outbox_events",
            "SELECT row_to_json(t)::text AS row_json FROM outbox_events t",
        ),
        (
            "webhook_deliveries",
            "SELECT row_to_json(t)::text AS row_json FROM webhook_deliveries t",
        ),
        (
            "audit_logs",
            "SELECT row_to_json(t)::text AS row_json FROM audit_logs t",
        ),
    ];

    for (table_name, query_sql) in core_tables {
        let rows = sqlx::query(query_sql).fetch_all(&pool).await?;
        assert!(
            !rows.is_empty(),
            "expected core table {table_name} to be populated before DLP scan"
        );
        for (row_idx, row) in rows.iter().enumerate() {
            let row_json: String = row.try_get("row_json")?;
            let leaks = scan_sensitive_card_leaks(&row_json, &TEST_PANS, &TEST_CVVS);
            assert!(
                leaks.is_empty(),
                "PCI DB leak detected in {table_name}[{row_idx}]: {leaks:?}\nrow={row_json}"
            );
            assert!(
                !row_json.contains("\"pan\":") && !row_json.contains("\"cvv\":"),
                "unexpected pan/cvv JSON key in {table_name}[{row_idx}]: {row_json}"
            );
        }
    }

    vault_handle.abort();
    sim_handle.abort();
    ephemeral.drop_db().await?;
    Ok(())
}
