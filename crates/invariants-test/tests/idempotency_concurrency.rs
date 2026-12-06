//! 20-way concurrent idempotency race tests for `POST /v1/payment_intents` and `/confirm`.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use domain::money::Currency;
use invariants_test::{
    EphemeralPostgresDb, build_test_api_router, create_merchant_with_api_key, spawn_vault_proxy,
};
use pop_simulator::MAGIC_CARD_APPROVE;
use serde_json::{Value, json};
use sqlx::Row;
use tokio::sync::Barrier;
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CONCURRENT_WORKERS: usize = 20;

async fn send_json(
    app: &Router,
    method_name: &str,
    uri: &str,
    headers: Vec<(&str, &str)>,
    body: Value,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error + Send + Sync>> {
    let mut builder = Request::builder()
        .method(method_name)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    for (k, v) in headers {
        builder = builder.header(k, v);
    }
    let req = builder.body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = app.clone().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await?;
    let parsed: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    Ok((status, parsed))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idempotency_20_way_concurrent_create_and_confirm_race()
-> Result<(), Box<dyn std::error::Error>> {
    let ephemeral = EphemeralPostgresDb::create_and_migrate().await?;
    let pool = ephemeral.pool().clone();

    let mock_pop = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/sim/v1/authorize"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(25))
                .set_body_json(json!({
                    "status": "CAPTURED",
                    "pop_reference": "wiremock_auth_001",
                    "auth_code": "APPR01",
                    "captured_amount": 5000
                })),
        )
        .expect(1)
        .mount(&mock_pop)
        .await;

    let mock_pop_url = Url::parse(&mock_pop.uri())?;
    let allowed_egress = format!("127.0.0.1:{}", mock_pop.address().port());
    let (vault_url, vault_handle) = spawn_vault_proxy(allowed_egress).await?;
    let app = build_test_api_router(pool.clone(), vault_url.clone(), mock_pop_url)?;

    let (merchant_id, api_key) =
        create_merchant_with_api_key(&pool, "Idempotency Race Corp", Currency::USD, 250, 30)
            .await?;
    let bearer = format!("Bearer {api_key}");

    // -------------------------------------------------------------------------
    // Phase 1: 20 concurrent POST /v1/payment_intents with identical Idempotency-Key
    // -------------------------------------------------------------------------
    let create_idem_key = format!("race-create-{}", Uuid::now_v7());
    let create_payload = json!({
        "amount_minor": 5000,
        "currency": "USD",
        "capture_method": "AUTOMATIC"
    });
    let create_barrier = Arc::new(Barrier::new(CONCURRENT_WORKERS));
    let mut create_handles = Vec::with_capacity(CONCURRENT_WORKERS);

    for _ in 0..CONCURRENT_WORKERS {
        let app_c = app.clone();
        let bearer_c = bearer.clone();
        let key_c = create_idem_key.clone();
        let payload_c = create_payload.clone();
        let barrier_c = Arc::clone(&create_barrier);
        create_handles.push(tokio::spawn(async move {
            barrier_c.wait().await;
            send_json(
                &app_c,
                "POST",
                "/v1/payment_intents",
                vec![
                    ("authorization", bearer_c.as_str()),
                    ("idempotency-key", key_c.as_str()),
                ],
                payload_c,
            )
            .await
        }));
    }

    let mut created_bodies = Vec::new();
    let mut create_conflicts = 0_usize;
    for handle in create_handles {
        let (status, body) = handle
            .await?
            .map_err(|e| format!("create task failed: {e}"))?;
        match status {
            StatusCode::CREATED => created_bodies.push(body),
            StatusCode::CONFLICT => {
                assert_eq!(
                    body.get("code").and_then(Value::as_str),
                    Some("IDEMPOTENCY_IN_PROGRESS")
                );
                create_conflicts += 1;
            }
            other => {
                return Err(format!("unexpected create status {other}: {body}").into());
            }
        }
    }

    assert!(
        !created_bodies.is_empty(),
        "expected at least one 201 Created response (conflicts={create_conflicts})"
    );
    let first_create_body = created_bodies
        .first()
        .ok_or("missing first 201 Created body")?
        .clone();
    let intent_id_str = first_create_body
        .get("intent")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .ok_or("missing intent.id in 201 response")?
        .to_owned();
    let client_secret = first_create_body
        .get("client_secret")
        .and_then(Value::as_str)
        .ok_or("missing client_secret in 201 response")?
        .to_owned();

    for body in &created_bodies {
        assert_eq!(
            body.get("intent")
                .and_then(|v| v.get("id"))
                .and_then(Value::as_str),
            Some(intent_id_str.as_str()),
            "all 201 responses must return the exact same PaymentIntent ID"
        );
    }

    let intent_count_row =
        sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM payment_intents WHERE merchant_id = $1")
            .bind(merchant_id.into_uuid())
            .fetch_one(&pool)
            .await?;
    let intent_count: i64 = intent_count_row.try_get("cnt")?;
    assert_eq!(
        intent_count, 1,
        "20-way create race must persist exactly 1 payment_intents row"
    );

    // -------------------------------------------------------------------------
    // Phase 2: 20 concurrent POST /v1/payment_intents/{id}/confirm with identical Idempotency-Key
    // -------------------------------------------------------------------------
    let http = reqwest::Client::new();
    let tok_resp: Value = http
        .post(vault_url.join("/vault/v1/tokens")?)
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
        .ok_or("missing vault token_id")?
        .to_owned();

    let confirm_idem_key = format!("race-confirm-{}", Uuid::now_v7());
    let confirm_uri = format!("/v1/payment_intents/{intent_id_str}/confirm");
    let confirm_payload = json!({
        "client_secret": client_secret,
        "token_id": token_id,
        "bin": tok_resp.get("bin"),
        "last4": tok_resp.get("last4"),
        "brand": tok_resp.get("brand"),
        "exp_month": 12,
        "exp_year": 2030
    });

    let confirm_barrier = Arc::new(Barrier::new(CONCURRENT_WORKERS));
    let mut confirm_handles = Vec::with_capacity(CONCURRENT_WORKERS);

    for _ in 0..CONCURRENT_WORKERS {
        let app_c = app.clone();
        let uri_c = confirm_uri.clone();
        let key_c = confirm_idem_key.clone();
        let payload_c = confirm_payload.clone();
        let barrier_c = Arc::clone(&confirm_barrier);
        confirm_handles.push(tokio::spawn(async move {
            barrier_c.wait().await;
            send_json(
                &app_c,
                "POST",
                &uri_c,
                vec![("idempotency-key", key_c.as_str())],
                payload_c,
            )
            .await
        }));
    }

    let mut confirm_ok_bodies = Vec::new();
    let mut confirm_conflicts = 0_usize;
    for handle in confirm_handles {
        let (status, body) = handle
            .await?
            .map_err(|e| format!("confirm task failed: {e}"))?;
        match status {
            StatusCode::OK => confirm_ok_bodies.push(body),
            StatusCode::CONFLICT => {
                assert_eq!(
                    body.get("code").and_then(Value::as_str),
                    Some("IDEMPOTENCY_IN_PROGRESS")
                );
                confirm_conflicts += 1;
            }
            other => {
                return Err(format!("unexpected confirm status {other}: {body}").into());
            }
        }
    }

    assert!(
        !confirm_ok_bodies.is_empty(),
        "expected at least one 200 OK confirm response (conflicts={confirm_conflicts})"
    );
    let canonical_confirm = confirm_ok_bodies
        .first()
        .ok_or("missing first 200 OK confirm response")?
        .clone();
    assert_eq!(
        canonical_confirm
            .get("intent")
            .and_then(|v| v.get("status"))
            .and_then(Value::as_str),
        Some("CAPTURED")
    );
    for body in &confirm_ok_bodies {
        assert_eq!(
            body, &canonical_confirm,
            "every 200 OK response from concurrent confirm must be identical"
        );
    }

    // Verify WireMock received EXACTLY 1 upstream authorize request
    let wiremock_requests = mock_pop
        .received_requests()
        .await
        .ok_or("wiremock request recording disabled")?;
    assert_eq!(
        wiremock_requests.len(),
        1,
        "20-way confirm race must trigger exactly 1 upstream PoP authorize call"
    );
    mock_pop.verify().await;

    let intent_uuid = Uuid::parse_str(&intent_id_str)?;
    let capture_journal_row = sqlx::query(
        "SELECT COUNT(*)::BIGINT AS cnt FROM ledger_journals WHERE payment_intent_id = $1 AND event_type = 'CAPTURE'",
    )
    .bind(intent_uuid)
    .fetch_one(&pool)
    .await?;
    let capture_journal_count: i64 = capture_journal_row.try_get("cnt")?;
    assert_eq!(
        capture_journal_count, 1,
        "20-way confirm race must produce exactly 1 CAPTURE ledger journal"
    );

    let attempt_row = sqlx::query(
        "SELECT COUNT(*)::BIGINT AS cnt FROM payment_attempts WHERE payment_intent_id = $1",
    )
    .bind(intent_uuid)
    .fetch_one(&pool)
    .await?;
    let attempt_count: i64 = attempt_row.try_get("cnt")?;
    assert_eq!(
        attempt_count, 1,
        "20-way confirm race must create exactly 1 payment_attempts row"
    );

    let trial_balances = ledger::verify_global_trial_balance(&pool).await?;
    for tb in trial_balances {
        assert!(tb.is_balanced);
        assert_eq!(tb.variance_minor, 0);
    }

    vault_handle.abort();
    ephemeral.drop_db().await?;
    Ok(())
}
