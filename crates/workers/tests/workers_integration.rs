//! Integration tests for `crates/workers` covering TC-01..TC-04, dead-lettering,
//! expired intent auto-void, and ledger trial-balance monitoring.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use sqlx::{Connection, PgConnection, PgPool};
use time::OffsetDateTime;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use url::Url;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use connector_kit::{DirectHttpClient, VaultForwardClient};
use domain::ids::{MerchantId, OutboxEventId, PaymentIntentId};
use domain::intent::{CaptureMethod, CardSummary, PaymentIntentStatus};
use domain::money::{Currency, PositiveMinorUnits};
use domain::secrets::Redacted;
use ledger::verify_global_trial_balance;
use pop_simulator::{MAGIC_CARD_APPROVE, MAGIC_CARD_TIMEOUT, SimulatorState, router as sim_router};
use routing::{
    CircuitBreakerConfig, CircuitBreakerRegistry, ConfirmIntentInput, CreateIntentInput,
    PaymentService, PoPRouter, PopRegistry,
};
use storage::merchants::{MerchantStatus, NewMerchant, create_merchant};
use storage::outbox::{OutboxStatus, enqueue_event};
use storage::payments::load_intent_by_id;
use storage::webhooks::{
    NewWebhookEndpoint, WebhookDeliveryRow, create_endpoint, list_deliveries_for_merchant,
};
use vault_proxy::crypto::SecretBuffer;
use vault_proxy::routes::{AppState as VaultAppState, TokenizeResponse, VaultConfig, build_router};
use workers::{
    DEFAULT_MAX_SIGNATURE_SKEW_SECS, WorkerError, build_webhook_http_client,
    run_ledger_integrity_check, run_reconciler_tick, run_webhook_tick, sign_webhook_payload,
    validate_webhook_target_url, verify_webhook_signature,
};

const TEST_VAULT_SERVICE_TOKEN: &str = "DEV_ONLY_test_vault_service_token_workers";
const TEST_ADVISORY_LOCK_ID: i64 = 11_001_001;

async fn acquire_db_test_lock() -> Result<PgConnection, Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://aegis:DEV_ONLY_aegis_pg_password_2026@localhost:5432/aegispay".to_owned()
    });
    let mut conn = PgConnection::connect(&url).await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(TEST_ADVISORY_LOCK_ID)
        .execute(&mut conn)
        .await?;
    Ok(conn)
}

struct TestHarness {
    pool: PgPool,
    vault_url: Url,
    http: DirectHttpClient,
    service: PaymentService,
    _vault_handle: JoinHandle<()>,
    _sim_handle: JoinHandle<()>,
}

async fn connect_test_pool() -> Result<PgPool, Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://aegis:DEV_ONLY_aegis_pg_password_2026@localhost:5432/aegispay".to_owned()
    });
    let pool = storage::create_pg_pool(&url, 16).await?;
    ensure_test_pop_configs(&pool).await?;
    Ok(pool)
}

async fn ensure_test_pop_configs(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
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
    .execute(pool)
    .await?;
    Ok(())
}

async fn spawn_harness() -> Result<TestHarness, Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;

    let sim_state = SimulatorState::new(
        Duration::from_millis(20),
        vec!["http://localhost:3000".to_owned()],
    );
    let sim_app = sim_router(sim_state);
    let sim_listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let sim_addr = sim_listener.local_addr()?;
    let sim_url = Url::parse(&format!("http://{sim_addr}"))?;
    let sim_handle = tokio::spawn(async move {
        let _ = axum::serve(sim_listener, sim_app).await;
    });

    let vault_cfg = VaultConfig {
        master_key: SecretBuffer::new(
            "DEV_ONLY_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        ),
        fingerprint_key: SecretBuffer::new(
            "DEV_ONLY_fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_owned(),
        ),
        service_token: SecretBuffer::new(TEST_VAULT_SERVICE_TOKEN.to_owned()),
        allowed_egress_hosts: format!("127.0.0.1:{}", sim_addr.port()),
        web_origin: None,
        cvv_ttl: Duration::from_secs(300),
    };
    let vault_state = VaultAppState::from_config(&vault_cfg)?;
    let vault_app = build_router(vault_state, None)?;
    let vault_listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let vault_addr = vault_listener.local_addr()?;
    let vault_url = Url::parse(&format!("http://{vault_addr}"))?;
    let vault_handle = tokio::spawn(async move {
        let _ = axum::serve(vault_listener, vault_app).await;
    });

    let vault_client = VaultForwardClient::new(vault_url.clone(), TEST_VAULT_SERVICE_TOKEN)?;
    let registry = Arc::new(PopRegistry::from_standard_pops(
        vault_client,
        sim_url,
        None,
    )?);

    let key_prefix = format!("test:workers:cb:{}", Uuid::now_v7().simple());
    let cb = CircuitBreakerRegistry::new(None, CircuitBreakerConfig::default())
        .with_key_prefix(key_prefix);
    let router = PoPRouter::new(pool.clone(), registry, Arc::new(cb));
    let service = PaymentService::new(pool.clone(), router);
    let http = DirectHttpClient::new()?;

    Ok(TestHarness {
        pool,
        vault_url,
        http,
        service,
        _vault_handle: vault_handle,
        _sim_handle: sim_handle,
    })
}

async fn create_test_merchant(
    pool: &PgPool,
    label: &str,
) -> Result<MerchantId, Box<dyn std::error::Error>> {
    let suffix = Uuid::now_v7().simple();
    let merchant = create_merchant(
        pool,
        &NewMerchant {
            id: None,
            name: format!("Workers Test {label}"),
            slug: format!("workers-{label}-{suffix}"),
            status: MerchantStatus::Active,
            default_currency: Currency::USD,
            fee_bps: 250,
            fee_fixed_minor: 30,
            auto_failover_enabled: true,
        },
    )
    .await?;
    Ok(merchant.id)
}

async fn tokenize_card(
    harness: &TestHarness,
    pan: &str,
) -> Result<CardSummary, Box<dyn std::error::Error>> {
    let url = harness.vault_url.join("/vault/v1/tokens")?;
    let resp = harness
        .http
        .post_json(
            &url,
            BTreeMap::new(),
            &serde_json::json!({
                "pan": pan,
                "cvv": "123",
                "exp_month": 12,
                "exp_year": 2030,
                "cardholder_name": "Workers Test Card"
            }),
        )
        .await?;
    assert_eq!(resp.status, 201);
    let tok: TokenizeResponse = resp.json()?;
    Ok(CardSummary::new(
        tok.token_id,
        tok.bin,
        tok.last4,
        tok.brand,
        tok.exp_month,
        tok.exp_year,
    )?)
}

async fn get_outbox_status_and_attempts(
    pool: &PgPool,
    event_id: OutboxEventId,
) -> Result<(String, i32, Option<String>), Box<dyn std::error::Error>> {
    let row = sqlx::query!(
        r#"
        SELECT status::text AS "status!", attempts, last_error
        FROM outbox_events
        WHERE id = $1
        "#,
        event_id.into_uuid()
    )
    .fetch_one(pool)
    .await?;
    Ok((row.status, row.attempts, row.last_error))
}

async fn list_outbox_event_types_for_aggregate(
    pool: &PgPool,
    aggregate_id: PaymentIntentId,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let rows = sqlx::query_scalar!(
        r#"
        SELECT event_type
        FROM outbox_events
        WHERE aggregate_id = $1
        ORDER BY created_at ASC
        "#,
        aggregate_id.into_uuid()
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

async fn mark_unrelated_outbox_delivered(
    pool: &PgPool,
    keep_merchant_id: MerchantId,
) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query!(
        r#"
        UPDATE outbox_events
        SET status = 'DELIVERED'::outbox_status,
            delivered_at = now()
        WHERE merchant_id <> $1
          AND status = 'PENDING'::outbox_status
        "#,
        keep_merchant_id.into_uuid()
    )
    .execute(pool)
    .await?;
    Ok(())
}

struct SequenceResponder {
    attempt: AtomicUsize,
}

impl Respond for SequenceResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let idx = self.attempt.fetch_add(1, Ordering::SeqCst);
        if idx < 2 {
            ResponseTemplate::new(500).set_body_string("simulated 500 failure")
        } else {
            ResponseTemplate::new(200).set_body_string("ok")
        }
    }
}

#[test]
fn hmac_signing_and_anti_replay_verification_unit() -> Result<(), Box<dyn std::error::Error>> {
    let secret = "whsec_unit_test_secret_12345";
    let body = r#"{"id":"evt_123","type":"payment_intent.succeeded"}"#;
    let ts = 1_700_000_000_i64;

    let header = sign_webhook_payload(secret, ts, body)?;
    assert!(header.starts_with("t=1700000000,v1="));

    assert!(verify_webhook_signature(
        secret,
        &header,
        body,
        ts + 30,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));
    assert!(!verify_webhook_signature(
        secret,
        &header,
        r#"{"id":"evt_123","type":"payment_intent.tampered"}"#,
        ts + 30,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));
    assert!(!verify_webhook_signature(
        "whsec_wrong_secret",
        &header,
        body,
        ts + 30,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));
    assert!(!verify_webhook_signature(
        secret,
        &header,
        body,
        ts + 301,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));
    assert!(!verify_webhook_signature(
        secret,
        "v1=deadbeef",
        body,
        ts,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));
    Ok(())
}

#[test]
fn tc03_ssrf_guard_blocks_metadata_loopback_private_and_internal_urls()
-> Result<(), Box<dyn std::error::Error>> {
    let blocked_urls = [
        "http://169.254.169.254/latest/meta-data",
        "http://127.0.0.1:8080/hook",
        "http://localhost:8090/sim/webhook-sink",
        "http://[::1]:8080/hook",
        "http://10.0.0.1/hook",
        "http://172.16.0.10/hook",
        "http://192.168.1.50/hook",
        "http://0.0.0.0:8080/hook",
        "http://[fe80::1]/hook",
        "http://[fc00::1]/hook",
        "http://[::ffff:169.254.169.254]/latest/meta-data",
        "http://metadata.google.internal/computeMetadata/v1/",
        "http://vault-proxy.local/hook",
    ];

    for raw in blocked_urls {
        let err = validate_webhook_target_url(raw, false);
        assert!(
            matches!(err, Err(WorkerError::SsrfBlocked(_))),
            "expected SSRF block for {raw}, got {err:?}"
        );
    }

    let non_http = validate_webhook_target_url("ftp://example.com/hook", false);
    assert!(matches!(non_http, Err(WorkerError::InvalidWebhookUrl(_))));

    assert!(validate_webhook_target_url("http://127.0.0.1:8090/sim/webhook-sink", true).is_ok());
    assert!(validate_webhook_target_url("https://webhooks.example.com/aegis", false).is_ok());
    Ok(())
}

#[tokio::test]
async fn tc01_hmac_signature_end_to_end_payment_capture_webhook()
-> Result<(), Box<dyn std::error::Error>> {
    let _lock = acquire_db_test_lock().await?;
    let harness = spawn_harness().await?;
    let merchant_id = create_test_merchant(&harness.pool, "tc01").await?;
    mark_unrelated_outbox_delivered(&harness.pool, merchant_id).await?;

    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/webhook"))
        .respond_with(ResponseTemplate::new(200).set_body_string("received"))
        .mount(&mock_server)
        .await;

    let secret = "whsec_tc01_signing_secret_2026";
    let endpoint = create_endpoint(
        &harness.pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id,
            url: format!("{}/webhook", mock_server.uri()),
            signing_secret_encrypted: Redacted::new(secret.to_owned()),
            enabled_events: vec!["payment_intent.succeeded".to_owned()],
            is_active: true,
        },
    )
    .await?;

    let card = tokenize_card(&harness, MAGIC_CARD_APPROVE).await?;
    let created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(5_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: Some("tc01@example.com".to_owned()),
            description: Some("TC-01 webhook HMAC test".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;

    let confirmed = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created.intent.id,
            card: Some(card),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(confirmed.intent.status, PaymentIntentStatus::Captured);

    let http = build_webhook_http_client()?;
    let processed = run_webhook_tick(&harness.pool, &http, true).await?;
    assert!(processed >= 1);

    let requests = mock_server
        .received_requests()
        .await
        .ok_or("wiremock did not record requests")?;
    assert_eq!(requests.len(), 1);
    let req = requests.first().ok_or("missing captured webhook request")?;

    let sig_header = req
        .headers
        .get("x-aegis-signature")
        .and_then(|v| v.to_str().ok())
        .ok_or("missing X-Aegis-Signature header")?;
    let event_id_header = req
        .headers
        .get("x-aegis-event-id")
        .and_then(|v| v.to_str().ok())
        .ok_or("missing X-Aegis-Event-Id header")?;
    assert!(event_id_header.starts_with("evt_"));

    let raw_body = std::str::from_utf8(&req.body)?;
    let now_unix = OffsetDateTime::now_utc().unix_timestamp();
    assert!(verify_webhook_signature(
        secret,
        sig_header,
        raw_body,
        now_unix,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));
    let tampered = format!("{raw_body} ");
    assert!(!verify_webhook_signature(
        secret,
        sig_header,
        &tampered,
        now_unix,
        DEFAULT_MAX_SIGNATURE_SKEW_SECS
    ));

    let envelope: serde_json::Value = serde_json::from_str(raw_body)?;
    assert_eq!(
        envelope.get("type").and_then(|v| v.as_str()),
        Some("payment_intent.succeeded")
    );
    assert_eq!(
        envelope.get("id").and_then(|v| v.as_str()),
        Some(event_id_header)
    );

    let deliveries = list_deliveries_for_merchant(&harness.pool, merchant_id, 20, 0).await?;
    assert_eq!(deliveries.len(), 1);
    let delivery = deliveries.first().ok_or("missing delivery row")?;
    assert_eq!(delivery.webhook_endpoint_id, endpoint.id);
    assert!(delivery.succeeded);
    assert_eq!(delivery.http_status, Some(200));

    Ok(())
}

#[tokio::test]
async fn tc02_webhook_retries_500_twice_then_200_and_dead_letters_after_5_failures()
-> Result<(), Box<dyn std::error::Error>> {
    let _lock = acquire_db_test_lock().await?;
    let pool = connect_test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "tc02").await?;
    mark_unrelated_outbox_delivered(&pool, merchant_id).await?;

    let mock_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/flaky"))
        .respond_with(SequenceResponder {
            attempt: AtomicUsize::new(0),
        })
        .mount(&mock_server)
        .await;

    let endpoint = create_endpoint(
        &pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id,
            url: format!("{}/flaky", mock_server.uri()),
            signing_secret_encrypted: Redacted::new("whsec_tc02_retry".to_owned()),
            enabled_events: vec!["*".to_owned()],
            is_active: true,
        },
    )
    .await?;

    let aggregate_id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    let event_id = enqueue_event(
        &mut tx,
        merchant_id,
        "payment_intent.succeeded",
        aggregate_id,
        serde_json::json!({ "amount_minor": 1000 }),
    )
    .await?;
    tx.commit().await?;

    let http = build_webhook_http_client()?;

    // Attempt 1 -> 500 -> PENDING with attempts = 1
    run_webhook_tick(&pool, &http, true).await?;
    let (status1, attempts1, _) = get_outbox_status_and_attempts(&pool, event_id).await?;
    assert_eq!(status1, OutboxStatus::Pending.as_str());
    assert_eq!(attempts1, 1);

    // Fast-forward next_attempt_at so Attempt 2 is immediately due
    sqlx::query!(
        "UPDATE outbox_events SET next_attempt_at = now() - interval '1 second' WHERE id = $1",
        event_id.into_uuid()
    )
    .execute(&pool)
    .await?;

    // Attempt 2 -> 500 -> PENDING with attempts = 2
    run_webhook_tick(&pool, &http, true).await?;
    let (status2, attempts2, _) = get_outbox_status_and_attempts(&pool, event_id).await?;
    assert_eq!(status2, OutboxStatus::Pending.as_str());
    assert_eq!(attempts2, 2);

    sqlx::query!(
        "UPDATE outbox_events SET next_attempt_at = now() - interval '1 second' WHERE id = $1",
        event_id.into_uuid()
    )
    .execute(&pool)
    .await?;

    // Attempt 3 -> 200 -> DELIVERED
    run_webhook_tick(&pool, &http, true).await?;
    let (status3, _, _) = get_outbox_status_and_attempts(&pool, event_id).await?;
    assert_eq!(status3, OutboxStatus::Delivered.as_str());

    let mut deliveries: Vec<WebhookDeliveryRow> =
        list_deliveries_for_merchant(&pool, merchant_id, 20, 0)
            .await?
            .into_iter()
            .filter(|d| d.outbox_event_id == event_id && d.webhook_endpoint_id == endpoint.id)
            .collect();
    deliveries.sort_by_key(|d| d.attempt_number);
    assert_eq!(deliveries.len(), 3);

    let d1 = deliveries.first().ok_or("missing attempt 1")?;
    let d2 = deliveries.get(1).ok_or("missing attempt 2")?;
    let d3 = deliveries.get(2).ok_or("missing attempt 3")?;
    assert_eq!(d1.attempt_number, 1);
    assert_eq!(d1.http_status, Some(500));
    assert!(!d1.succeeded);
    assert_eq!(d2.attempt_number, 2);
    assert_eq!(d2.http_status, Some(500));
    assert!(!d2.succeeded);
    assert_eq!(d3.attempt_number, 3);
    assert_eq!(d3.http_status, Some(200));
    assert!(d3.succeeded);

    // Also verify 5 consecutive 500s transition an event to DEAD_LETTER
    Mock::given(method("POST"))
        .and(path("/always_fail"))
        .respond_with(ResponseTemplate::new(500).set_body_string("always down"))
        .mount(&mock_server)
        .await;

    let dlq_merchant = create_test_merchant(&pool, "tc02-dlq").await?;
    mark_unrelated_outbox_delivered(&pool, dlq_merchant).await?;
    create_endpoint(
        &pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id: dlq_merchant,
            url: format!("{}/always_fail", mock_server.uri()),
            signing_secret_encrypted: Redacted::new("whsec_tc02_dlq".to_owned()),
            enabled_events: vec!["*".to_owned()],
            is_active: true,
        },
    )
    .await?;

    let mut tx2 = pool.begin().await?;
    let dlq_event_id = enqueue_event(
        &mut tx2,
        dlq_merchant,
        "payment_intent.failed",
        Uuid::now_v7(),
        serde_json::json!({ "reason": "test" }),
    )
    .await?;
    tx2.commit().await?;

    for _ in 0..5 {
        sqlx::query!(
            "UPDATE outbox_events SET next_attempt_at = now() - interval '1 second' WHERE id = $1",
            dlq_event_id.into_uuid()
        )
        .execute(&pool)
        .await?;
        run_webhook_tick(&pool, &http, true).await?;
    }

    let (dlq_status, dlq_attempts, _) = get_outbox_status_and_attempts(&pool, dlq_event_id).await?;
    assert_eq!(dlq_status, OutboxStatus::DeadLetter.as_str());
    assert_eq!(dlq_attempts, 5);

    Ok(())
}

#[tokio::test]
async fn tc03_ssrf_blocks_metadata_delivery_in_worker_tick_without_socket_connection()
-> Result<(), Box<dyn std::error::Error>> {
    let _lock = acquire_db_test_lock().await?;
    let pool = connect_test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "tc03").await?;
    mark_unrelated_outbox_delivered(&pool, merchant_id).await?;

    let endpoint = create_endpoint(
        &pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id,
            url: "http://169.254.169.254/latest/meta-data".to_owned(),
            signing_secret_encrypted: Redacted::new("whsec_tc03_ssrf".to_owned()),
            enabled_events: vec!["*".to_owned()],
            is_active: true,
        },
    )
    .await?;

    let mut tx = pool.begin().await?;
    let event_id = enqueue_event(
        &mut tx,
        merchant_id,
        "payment_intent.succeeded",
        Uuid::now_v7(),
        serde_json::json!({ "ok": true }),
    )
    .await?;
    tx.commit().await?;

    let http = build_webhook_http_client()?;
    let processed = run_webhook_tick(&pool, &http, false).await?;
    assert_eq!(processed, 1);

    let deliveries = list_deliveries_for_merchant(&pool, merchant_id, 10, 0).await?;
    assert_eq!(deliveries.len(), 1);
    let delivery = deliveries.first().ok_or("missing blocked delivery row")?;
    assert_eq!(delivery.outbox_event_id, event_id);
    assert_eq!(delivery.webhook_endpoint_id, endpoint.id);
    assert!(!delivery.succeeded);
    assert_eq!(delivery.http_status, None);
    let err_msg = delivery
        .error_message
        .as_deref()
        .ok_or("missing SSRF error_message")?;
    assert!(
        err_msg.contains("SSRF") || err_msg.contains("forbidden"),
        "unexpected error_message: {err_msg}"
    );

    Ok(())
}

#[tokio::test]
async fn tc04_reconciler_recovers_timeout_card_and_voids_expired_intents()
-> Result<(), Box<dyn std::error::Error>> {
    let _lock = acquire_db_test_lock().await?;
    let harness = spawn_harness().await?;
    let merchant_id = create_test_merchant(&harness.pool, "tc04").await?;
    let card = tokenize_card(&harness, MAGIC_CARD_TIMEOUT).await?;

    // Clear any stale UNKNOWN_PENDING_RECON rows from prior interrupted test runs so our
    // batch limit=25 processes these freshly created intents deterministically.
    sqlx::query!(
        r#"
        UPDATE payment_intents
        SET status = 'FAILED'::payment_intent_status,
            failure_code = 'UNKNOWN',
            failure_message = 'cleaned up stale test row'
        WHERE status = 'UNKNOWN_PENDING_RECON'::payment_intent_status
          AND merchant_id <> $1
        "#,
        merchant_id.into_uuid()
    )
    .execute(&harness.pool)
    .await?;

    // 1. Automatic capture timeout -> recovers to CAPTURED + balanced ledger + payment_intent.succeeded
    let auto_created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(7_500)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: Some("TC-04 auto capture timeout".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: Some(3_600),
        })
        .await?;

    let auto_confirmed = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: auto_created.intent.id,
            card: Some(card.clone()),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(
        auto_confirmed.intent.status,
        PaymentIntentStatus::UnknownPendingRecon
    );

    // 2. Manual capture timeout -> recovers to AUTHORIZED + balanced ledger + payment_intent.authorized
    let manual_created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(4_200)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Manual,
            customer_email: None,
            description: Some("TC-04 manual auth timeout".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: Some(3_600),
        })
        .await?;

    let manual_confirmed = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: manual_created.intent.id,
            card: Some(card.clone()),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(
        manual_confirmed.intent.status,
        PaymentIntentStatus::UnknownPendingRecon
    );

    // 3. Expired timeout intent -> calls connector.void and recovers to VOIDED
    let expired_created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(3_100)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Manual,
            customer_email: None,
            description: Some("TC-04 expired timeout auto-void".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: Some(3_600),
        })
        .await?;

    let expired_confirmed = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: expired_created.intent.id,
            card: Some(card),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(
        expired_confirmed.intent.status,
        PaymentIntentStatus::UnknownPendingRecon
    );

    // Simulate checkout expiration occurring after authorization timed out upstream.
    sqlx::query!(
        "UPDATE payment_intents SET expires_at = now() - interval '60 seconds' WHERE id = $1",
        expired_created.intent.id.into_uuid()
    )
    .execute(&harness.pool)
    .await?;

    let resolved = run_reconciler_tick(&harness.service, 0).await?;
    assert_eq!(resolved, 3);

    let auto_after = load_intent_by_id(&harness.pool, auto_created.intent.id)
        .await?
        .ok_or("missing auto_after intent")?;
    assert_eq!(auto_after.status, PaymentIntentStatus::Captured);
    assert_eq!(auto_after.captured_minor, 7_500);
    let auto_events =
        list_outbox_event_types_for_aggregate(&harness.pool, auto_created.intent.id).await?;
    assert!(auto_events.iter().any(|e| e == "payment_intent.succeeded"));

    let manual_after = load_intent_by_id(&harness.pool, manual_created.intent.id)
        .await?
        .ok_or("missing manual_after intent")?;
    assert_eq!(manual_after.status, PaymentIntentStatus::Authorized);
    let manual_events =
        list_outbox_event_types_for_aggregate(&harness.pool, manual_created.intent.id).await?;
    assert!(
        manual_events
            .iter()
            .any(|e| e == "payment_intent.authorized")
    );

    let expired_after = load_intent_by_id(&harness.pool, expired_created.intent.id)
        .await?
        .ok_or("missing expired_after intent")?;
    assert_eq!(expired_after.status, PaymentIntentStatus::Voided);
    let expired_events =
        list_outbox_event_types_for_aggregate(&harness.pool, expired_created.intent.id).await?;
    assert!(expired_events.iter().any(|e| e == "payment_intent.voided"));

    // Verify global trial balance & ledger integrity monitor report healthy = true
    let trial = verify_global_trial_balance(&harness.pool).await?;
    assert!(
        trial
            .iter()
            .all(|row| row.is_balanced && row.variance_minor == 0)
    );

    let healthy_flag = AtomicBool::new(false);
    let is_healthy = run_ledger_integrity_check(&harness.pool, &healthy_flag).await?;
    assert!(is_healthy);
    assert!(healthy_flag.load(Ordering::SeqCst));

    Ok(())
}
