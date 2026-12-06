//! End-to-end integration tests for `crates/routing` (TC-01..TC-05 + 3DS, Void, Recon, Isolation).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use url::Url;
use uuid::Uuid;

use connector_kit::{DirectHttpClient, VaultForwardClient};
use domain::connector::{
    AuthRequest, BoxFuture, CanonicalDeclineCode, CaptureRequest, ConnectorError, ConnectorOutcome,
    InquiryOutcome, InquiryRequest, ProcessorConnector, RefundRequest, VoidRequest,
};
use domain::ids::{MerchantId, PaymentIntentId};
use domain::intent::{
    CaptureMethod, CardSummary, PaymentIntentStatus, ReconProofSource, ReconResolution,
    ReconciliationProof,
};
use domain::money::{Currency, PositiveMinorUnits};
use ledger::{JournalFilter, get_journal_with_entries, list_journals, verify_global_trial_balance};
use pop_simulator::{
    FaultInjectionUpdate, MAGIC_CARD_3DS, MAGIC_CARD_APPROVE, MAGIC_CARD_INSUFFICIENT_FUNDS,
    MAGIC_CARD_SOFT_DECLINE_PRIMARY, MAGIC_CARD_TIMEOUT, PROVIDER_BACKUP, PROVIDER_PRIMARY,
    SimulatorState, router as sim_router,
};
use routing::{
    CaptureIntentInput, CircuitBreakerConfig, CircuitBreakerRegistry, CircuitState,
    Complete3dsInput, ConfirmIntentInput, CreateIntentInput, CreateRefundInput, PaymentService,
    PaymentServiceError, PoPRouter, PopRegistry, VoidIntentInput,
};
use storage::merchants::{MerchantStatus, NewMerchant, create_merchant};
use storage::outbox::OutboxEventRow;
use storage::payments::{PaymentAttemptStatus, RefundStatus};
use vault_proxy::crypto::SecretBuffer;
use vault_proxy::routes::{AppState as VaultAppState, TokenizeResponse, VaultConfig, build_router};

const TEST_VAULT_SERVICE_TOKEN: &str = "DEV_ONLY_test_vault_service_token_routing";

struct TestHarness {
    pool: PgPool,
    vault_url: Url,
    sim_url: Url,
    http: DirectHttpClient,
    service: PaymentService,
    circuit_breakers: Arc<CircuitBreakerRegistry>,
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

async fn spawn_harness(
    cb_config: CircuitBreakerConfig,
) -> Result<TestHarness, Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;

    // Start in-process pop-simulator on an ephemeral port.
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

    // Start in-process real vault-proxy allowlisting this simulator instance.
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
        sim_url.clone(),
        None,
    )?);

    let valkey_url =
        std::env::var("VALKEY_URL").unwrap_or_else(|_| "redis://localhost:6379".to_owned());
    let key_prefix = format!("test:cb:{}", Uuid::now_v7().simple());
    let cb = match CircuitBreakerRegistry::from_valkey_url_with_config(&valkey_url, cb_config).await
    {
        Ok(reg) => reg.with_key_prefix(key_prefix),
        Err(_) => CircuitBreakerRegistry::new(None, cb_config).with_key_prefix(key_prefix),
    };
    let circuit_breakers = Arc::new(cb);

    let router = PoPRouter::new(pool.clone(), registry, Arc::clone(&circuit_breakers));
    let service = PaymentService::new(pool.clone(), router);
    let http = DirectHttpClient::new()?;

    Ok(TestHarness {
        pool,
        vault_url,
        sim_url,
        http,
        service,
        circuit_breakers,
        _vault_handle: vault_handle,
        _sim_handle: sim_handle,
    })
}

async fn create_test_merchant(
    pool: &PgPool,
    label: &str,
    status: MerchantStatus,
    auto_failover: bool,
) -> Result<MerchantId, Box<dyn std::error::Error>> {
    let suffix = Uuid::now_v7().simple();
    let merchant = create_merchant(
        pool,
        &NewMerchant {
            id: None,
            name: format!("Routing Test {label}"),
            slug: format!("routing-{label}-{suffix}"),
            status,
            default_currency: Currency::USD,
            fee_bps: 250,
            fee_fixed_minor: 30,
            auto_failover_enabled: auto_failover,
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
                "cardholder_name": "Test Cardholder"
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

async fn list_outbox_for_aggregate(
    pool: &PgPool,
    aggregate_id: Uuid,
) -> Result<Vec<OutboxEventRow>, Box<dyn std::error::Error>> {
    let rows = sqlx::query!(
        r#"
        SELECT
            id,
            merchant_id,
            event_type,
            aggregate_id,
            payload,
            status::text AS "status!",
            attempts,
            next_attempt_at,
            last_error,
            delivered_at,
            created_at,
            updated_at
        FROM outbox_events
        WHERE aggregate_id = $1
        ORDER BY created_at ASC
        "#,
        aggregate_id
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(OutboxEventRow {
            id: domain::ids::OutboxEventId::from_uuid(row.id),
            merchant_id: MerchantId::from_uuid(row.merchant_id),
            event_type: row.event_type,
            aggregate_id: row.aggregate_id,
            payload: row.payload,
            status: row.status.parse()?,
            attempts: row.attempts,
            next_attempt_at: row.next_attempt_at,
            last_error: row.last_error,
            delivered_at: row.delivered_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    Ok(out)
}

#[tokio::test]
async fn tc01_auto_capture_end_to_end() -> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_harness(CircuitBreakerConfig::default()).await?;
    let merchant_id =
        create_test_merchant(&harness.pool, "tc01", MerchantStatus::Active, true).await?;
    let card = tokenize_card(&harness, MAGIC_CARD_APPROVE).await?;

    let created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(10_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: Some("buyer@example.com".to_owned()),
            description: Some("TC-01 Order".to_owned()),
            metadata: serde_json::json!({ "order": "tc01" }),
            expires_in_seconds: None,
        })
        .await?;
    assert_eq!(created.intent.status, PaymentIntentStatus::Created);
    assert!(created.client_secret().starts_with("cs_test_"));

    let confirmed = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created.intent.id,
            card: Some(card),
            client_secret: Some(created.client_secret.clone()),
            three_ds_otp: None,
            idempotency_key: Some("idem-tc01".to_owned()),
        })
        .await?;

    assert_eq!(confirmed.intent.status, PaymentIntentStatus::Captured);
    assert_eq!(confirmed.intent.captured_minor, 10_000);
    assert_eq!(confirmed.attempts.len(), 1);
    let attempt = confirmed.attempts.first().ok_or("missing attempt 1")?;
    assert_eq!(attempt.provider_id, PROVIDER_PRIMARY);
    assert_eq!(attempt.status, PaymentAttemptStatus::Captured);
    assert!(attempt.latency_ms.is_some());

    let journals = list_journals(
        &harness.pool,
        &JournalFilter {
            payment_intent_id: Some(created.intent.id),
            limit: 20,
            offset: 0,
            ..Default::default()
        },
    )
    .await?;
    assert!(journals.iter().any(|j| j.event_type == "AUTH_HOLD"));
    assert!(journals.iter().any(|j| j.event_type == "AUTH_RELEASE"));
    assert!(journals.iter().any(|j| j.event_type == "CAPTURE"));

    for summary in &journals {
        let full = get_journal_with_entries(&harness.pool, summary.id)
            .await?
            .ok_or("missing journal details")?;
        let debits: i64 = full
            .entries
            .iter()
            .filter(|e| e.direction == ledger::EntryDirection::Debit)
            .map(|e| e.amount_minor)
            .sum();
        let credits: i64 = full
            .entries
            .iter()
            .filter(|e| e.direction == ledger::EntryDirection::Credit)
            .map(|e| e.amount_minor)
            .sum();
        assert_eq!(debits, credits);
    }

    let trial = verify_global_trial_balance(&harness.pool).await?;
    for row in &trial {
        assert!(row.is_balanced, "currency {} imbalanced", row.currency);
    }

    let outbox = list_outbox_for_aggregate(&harness.pool, created.intent.id.into_uuid()).await?;
    assert_eq!(outbox.len(), 1);
    let evt = outbox.first().ok_or("missing outbox event")?;
    assert_eq!(evt.event_type, "payment_intent.succeeded");

    Ok(())
}

#[tokio::test]
async fn tc02_soft_decline_cascades_to_backup_pop() -> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_harness(CircuitBreakerConfig::default()).await?;
    let merchant_id =
        create_test_merchant(&harness.pool, "tc02", MerchantStatus::Active, true).await?;
    let card = tokenize_card(&harness, MAGIC_CARD_SOFT_DECLINE_PRIMARY).await?;

    let created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(5_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: Some("TC-02 Failover".to_owned()),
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
    assert_eq!(confirmed.attempts.len(), 2);

    let first = confirmed.attempts.first().ok_or("missing attempt #1")?;
    let second = confirmed.attempts.get(1).ok_or("missing attempt #2")?;
    assert_eq!(first.provider_id, PROVIDER_PRIMARY);
    assert_eq!(first.status, PaymentAttemptStatus::SoftDeclined);
    assert_eq!(
        first.canonical_decline_code,
        Some(CanonicalDeclineCode::IssuerUnavailable)
    );
    assert_eq!(second.provider_id, PROVIDER_BACKUP);
    assert_eq!(second.status, PaymentAttemptStatus::Captured);

    let outbox = list_outbox_for_aggregate(&harness.pool, created.intent.id.into_uuid()).await?;
    assert!(
        outbox
            .iter()
            .any(|e| e.event_type == "payment_intent.succeeded")
    );

    // Also verify auto_failover_enabled = false does NOT failover.
    let no_failover_merchant = create_test_merchant(
        &harness.pool,
        "tc02_nofailover",
        MerchantStatus::Active,
        false,
    )
    .await?;
    let card2 = tokenize_card(&harness, MAGIC_CARD_SOFT_DECLINE_PRIMARY).await?;
    let created2 = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id: no_failover_merchant,
            amount: PositiveMinorUnits::new(2_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: None,
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;
    let res2 = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(no_failover_merchant),
            payment_intent_id: created2.intent.id,
            card: Some(card2),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(res2.intent.status, PaymentIntentStatus::Failed);
    assert_eq!(res2.attempts.len(), 1);

    Ok(())
}

#[tokio::test]
async fn tc03_timeout_transitions_to_unknown_pending_recon_and_resolves()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_harness(CircuitBreakerConfig::default()).await?;
    let merchant_id =
        create_test_merchant(&harness.pool, "tc03", MerchantStatus::Active, true).await?;
    let card = tokenize_card(&harness, MAGIC_CARD_TIMEOUT).await?;

    let created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(7_500)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: Some("TC-03 Timeout".to_owned()),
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

    assert_eq!(
        confirmed.intent.status,
        PaymentIntentStatus::UnknownPendingRecon
    );
    assert_eq!(confirmed.attempts.len(), 1);
    let attempt = confirmed.attempts.first().ok_or("missing attempt")?;
    assert_eq!(attempt.status, PaymentAttemptStatus::TimeoutAmbiguous);

    // Zero premature ledger journals posted while UNKNOWN_PENDING_RECON.
    let journals_before = list_journals(
        &harness.pool,
        &JournalFilter {
            payment_intent_id: Some(created.intent.id),
            limit: 10,
            offset: 0,
            ..Default::default()
        },
    )
    .await?;
    assert!(journals_before.is_empty());

    let outbox = list_outbox_for_aggregate(&harness.pool, created.intent.id.into_uuid()).await?;
    assert!(
        outbox
            .iter()
            .any(|e| e.event_type == "payment_intent.pending_reconciliation")
    );

    // Resolve via ReconciliationProof -> Captured
    let proof = ReconciliationProof::new(
        ReconProofSource::PopInquiry {
            provider_id: attempt.provider_id.clone(),
            attempt_id: attempt.id,
            pop_reference: Some("sim_tx_recon_001".to_owned()),
        },
        ReconResolution::Captured {
            pop_reference: "sim_tx_recon_001".to_owned(),
            auth_code: Some("APPR95".to_owned()),
            captured_amount: PositiveMinorUnits::new(7_500)?,
        },
        OffsetDateTime::now_utc(),
    );
    let resolved = harness
        .service
        .resolve_unknown_intent(created.intent.id, &proof)
        .await?;
    assert_eq!(resolved.status, PaymentIntentStatus::Captured);
    assert_eq!(resolved.captured_minor, 7_500);

    let journals_after = list_journals(
        &harness.pool,
        &JournalFilter {
            payment_intent_id: Some(created.intent.id),
            limit: 10,
            offset: 0,
            ..Default::default()
        },
    )
    .await?;
    assert!(journals_after.iter().any(|j| j.event_type == "AUTH_HOLD"));
    assert!(
        journals_after
            .iter()
            .any(|j| j.event_type == "AUTH_RELEASE")
    );
    assert!(journals_after.iter().any(|j| j.event_type == "CAPTURE"));

    Ok(())
}

#[tokio::test]
async fn tc04_partial_capture_two_partial_refunds_and_over_refund_rejected()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_harness(CircuitBreakerConfig::default()).await?;
    let merchant_id =
        create_test_merchant(&harness.pool, "tc04", MerchantStatus::Active, true).await?;
    let card = tokenize_card(&harness, MAGIC_CARD_APPROVE).await?;

    // 1. Auth $100 (10_000) manually
    let created = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(10_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Manual,
            customer_email: None,
            description: Some("TC-04 Partial Capture & Refund".to_owned()),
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
    assert_eq!(confirmed.intent.status, PaymentIntentStatus::Authorized);

    // 2. Capture $80 (8_000)
    let captured = harness
        .service
        .capture_intent(CaptureIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created.intent.id,
            amount: Some(PositiveMinorUnits::new(8_000)?),
            idempotency_key: None,
        })
        .await?;
    assert_eq!(captured.status, PaymentIntentStatus::PartiallyCaptured);
    assert_eq!(captured.captured_minor, 8_000);

    // 3. Refund $30 (3_000)
    let ref1 = harness
        .service
        .create_refund(CreateRefundInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created.intent.id,
            amount: Some(PositiveMinorUnits::new(3_000)?),
            reason: Some("partial_1".to_owned()),
            idempotency_key: None,
        })
        .await?;
    assert_eq!(ref1.refund.status, RefundStatus::Succeeded);
    assert_eq!(ref1.intent.status, PaymentIntentStatus::PartiallyRefunded);
    assert_eq!(ref1.intent.refunded_minor, 3_000);

    // 4. Refund $50 (5_000) -> full captured $80 refunded, status REFUNDED
    let ref2 = harness
        .service
        .create_refund(CreateRefundInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created.intent.id,
            amount: Some(PositiveMinorUnits::new(5_000)?),
            reason: Some("partial_2".to_owned()),
            idempotency_key: None,
        })
        .await?;
    assert_eq!(ref2.refund.status, RefundStatus::Succeeded);
    assert_eq!(ref2.intent.status, PaymentIntentStatus::Refunded);
    assert_eq!(ref2.intent.refunded_minor, 8_000);

    // Check refund outbox rows
    let ref1_outbox = list_outbox_for_aggregate(&harness.pool, ref1.refund.id.into_uuid()).await?;
    let ref2_outbox = list_outbox_for_aggregate(&harness.pool, ref2.refund.id.into_uuid()).await?;
    assert!(
        ref1_outbox
            .iter()
            .any(|e| e.event_type == "refund.succeeded")
    );
    assert!(
        ref2_outbox
            .iter()
            .any(|e| e.event_type == "refund.succeeded")
    );

    // 5. Third refund of $1 (100) -> rejected with RefundExceedsCapturedAmount
    let err = harness
        .service
        .create_refund(CreateRefundInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created.intent.id,
            amount: Some(PositiveMinorUnits::new(100)?),
            reason: Some("over_refund".to_owned()),
            idempotency_key: None,
        })
        .await;
    assert!(matches!(
        err,
        Err(PaymentServiceError::RefundExceedsCapturedAmount { .. })
    ));

    let trial = verify_global_trial_balance(&harness.pool).await?;
    for row in &trial {
        assert!(row.is_balanced, "currency {} imbalanced", row.currency);
    }

    Ok(())
}

#[tokio::test]
async fn tc05_circuit_breaker_trips_after_five_503s_and_routes_to_backup()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_harness(CircuitBreakerConfig::default()).await?;
    let merchant_id =
        create_test_merchant(&harness.pool, "tc05", MerchantStatus::Active, true).await?;

    // Inject HTTP 503 on pop_sim_primary
    let fault_url = harness.sim_url.join("/sim/v1/admin/fault-injection")?;
    let fault_resp = harness
        .http
        .post_json(
            &fault_url,
            BTreeMap::new(),
            &serde_json::to_value(FaultInjectionUpdate {
                provider_id: PROVIDER_PRIMARY.to_owned(),
                force_503: true,
            })?,
        )
        .await?;
    assert_eq!(fault_resp.status, 200);

    // Send 5 payments -> each hits pop_sim_primary -> 503 -> UNKNOWN_PENDING_RECON
    for idx in 0..5 {
        let card = tokenize_card(&harness, MAGIC_CARD_APPROVE).await?;
        let created = harness
            .service
            .create_intent(CreateIntentInput {
                merchant_id,
                amount: PositiveMinorUnits::new(1_500 + idx)?,
                currency: Currency::USD,
                capture_method: CaptureMethod::Automatic,
                customer_email: None,
                description: Some(format!("TC-05 failure {idx}")),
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
        assert_eq!(
            confirmed.intent.status,
            PaymentIntentStatus::UnknownPendingRecon
        );
    }

    let cb_status = harness.circuit_breakers.status(PROVIDER_PRIMARY).await;
    assert_eq!(cb_status.state, CircuitState::Open);
    assert_eq!(cb_status.consecutive_failures, 5);

    // 6th request routes immediately to pop_sim_backup with 1 attempt (skips pop_sim_primary)
    let card6 = tokenize_card(&harness, MAGIC_CARD_APPROVE).await?;
    let created6 = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(3_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: Some("TC-05 immediate backup".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;

    let confirmed6 = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: created6.intent.id,
            card: Some(card6),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(confirmed6.intent.status, PaymentIntentStatus::Captured);
    assert_eq!(confirmed6.attempts.len(), 1);
    let only_attempt = confirmed6.attempts.first().ok_or("missing attempt")?;
    assert_eq!(only_attempt.provider_id, PROVIDER_BACKUP);

    // Admin reset closes the breaker again
    let reset_status = harness.circuit_breakers.reset(PROVIDER_PRIMARY).await;
    assert_eq!(reset_status.state, CircuitState::Closed);

    Ok(())
}

#[tokio::test]
async fn three_ds_void_hard_decline_and_suspended_merchant_flows()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = spawn_harness(CircuitBreakerConfig::default()).await?;

    // 1. Suspended merchant check
    let suspended_id =
        create_test_merchant(&harness.pool, "suspended", MerchantStatus::Suspended, true).await?;
    let suspended_res = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id: suspended_id,
            amount: PositiveMinorUnits::new(1_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: None,
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await;
    assert!(matches!(
        suspended_res,
        Err(PaymentServiceError::MerchantSuspended(id)) if id == suspended_id
    ));

    let merchant_id =
        create_test_merchant(&harness.pool, "extra", MerchantStatus::Active, true).await?;

    // 2. 3DS2 challenge -> complete_3ds
    let card_3ds = tokenize_card(&harness, MAGIC_CARD_3DS).await?;
    let intent_3ds = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(4_200)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: Some("3DS test".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;
    let challenge = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: intent_3ds.intent.id,
            card: Some(card_3ds),
            client_secret: Some(intent_3ds.client_secret.clone()),
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(challenge.intent.status, PaymentIntentStatus::RequiresAction);
    assert!(challenge.intent.next_action.is_some());

    let completed_3ds = harness
        .service
        .complete_3ds(Complete3dsInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: intent_3ds.intent.id,
            client_secret: Some(intent_3ds.client_secret),
            three_ds_otp: "123456".to_owned(),
            idempotency_key: None,
        })
        .await?;
    assert_eq!(completed_3ds.intent.status, PaymentIntentStatus::Captured);
    assert_eq!(completed_3ds.attempts.len(), 2);

    // 3. Manual auth -> void
    let card_ok = tokenize_card(&harness, MAGIC_CARD_APPROVE).await?;
    let intent_void = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(6_000)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Manual,
            customer_email: None,
            description: Some("Void test".to_owned()),
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;
    let authed = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: intent_void.intent.id,
            card: Some(card_ok),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(authed.intent.status, PaymentIntentStatus::Authorized);

    let voided = harness
        .service
        .void_intent(VoidIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: intent_void.intent.id,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(voided.status, PaymentIntentStatus::Voided);

    let void_journals = list_journals(
        &harness.pool,
        &JournalFilter {
            payment_intent_id: Some(intent_void.intent.id),
            limit: 10,
            offset: 0,
            ..Default::default()
        },
    )
    .await?;
    assert!(void_journals.iter().any(|j| j.event_type == "AUTH_HOLD"));
    assert!(void_journals.iter().any(|j| j.event_type == "AUTH_VOID"));

    // 4. Hard decline (no failover even when auto_failover_enabled = true)
    let card_decline = tokenize_card(&harness, MAGIC_CARD_INSUFFICIENT_FUNDS).await?;
    let intent_dec = harness
        .service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(2_500)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: None,
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;
    let declined = harness
        .service
        .confirm_intent(ConfirmIntentInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: intent_dec.intent.id,
            card: Some(card_decline),
            client_secret: None,
            three_ds_otp: None,
            idempotency_key: None,
        })
        .await?;
    assert_eq!(declined.intent.status, PaymentIntentStatus::Failed);
    assert_eq!(declined.attempts.len(), 1);
    assert_eq!(
        declined.intent.failure_code,
        Some(CanonicalDeclineCode::InsufficientFunds)
    );

    Ok(())
}

struct LockProbingConnector {
    pool: PgPool,
    provider_id: String,
}

impl ProcessorConnector for LockProbingConnector {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn authorize<'a>(
        &'a self,
        req: &'a AuthRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        let pool = self.pool.clone();
        let intent_id: PaymentIntentId = req.payment_intent_id;
        Box::pin(async move {
            // If Tx 1 were still holding an open transaction/lock on this intent row,
            // SELECT ... FOR UPDATE NOWAIT would immediately fail with SQLSTATE 55P03!
            let mut tx = pool
                .begin()
                .await
                .map_err(|e| ConnectorError::Transport(e.to_string()))?;
            let locked = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM payment_intents WHERE id = $1 FOR UPDATE NOWAIT",
            )
            .bind(intent_id.into_uuid())
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                ConnectorError::Transport(format!("row still locked during PoP call: {e}"))
            })?;
            assert_eq!(locked, intent_id.into_uuid());
            tx.rollback()
                .await
                .map_err(|e| ConnectorError::Transport(e.to_string()))?;

            Ok(ConnectorOutcome::Captured {
                pop_reference: format!("probe_ref_{}", req.attempt_id),
                auth_code: Some("PROBE1".to_owned()),
                latency_ms: 5,
            })
        })
    }

    fn capture<'a>(
        &'a self,
        _req: &'a CaptureRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async { Err(ConnectorError::UnsupportedOperation("capture".to_owned())) })
    }

    fn void<'a>(
        &'a self,
        _req: &'a VoidRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async { Err(ConnectorError::UnsupportedOperation("void".to_owned())) })
    }

    fn refund<'a>(
        &'a self,
        _req: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async { Err(ConnectorError::UnsupportedOperation("refund".to_owned())) })
    }

    fn inquiry<'a>(
        &'a self,
        _req: &'a InquiryRequest,
    ) -> BoxFuture<'a, Result<InquiryOutcome, ConnectorError>> {
        Box::pin(async { Ok(InquiryOutcome::StillPending) })
    }
}

#[tokio::test]
async fn zero_db_transaction_held_across_connector_network_call()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "nolock", MerchantStatus::Active, true).await?;

    let mut registry = PopRegistry::new();
    registry.register(Arc::new(LockProbingConnector {
        pool: pool.clone(),
        provider_id: PROVIDER_PRIMARY.to_owned(),
    }));

    let cb = Arc::new(CircuitBreakerRegistry::in_memory());
    let router = PoPRouter::new(pool.clone(), Arc::new(registry), cb);
    let service = PaymentService::new(pool, router);

    let created = service
        .create_intent(CreateIntentInput {
            merchant_id,
            amount: PositiveMinorUnits::new(1_200)?,
            currency: Currency::USD,
            capture_method: CaptureMethod::Automatic,
            customer_email: None,
            description: None,
            metadata: serde_json::json!({}),
            expires_in_seconds: None,
        })
        .await?;

    let tok = domain::ids::VaultTokenId::parse("tok_0193a8f2b1c470008000000000000099")?;
    let card = CardSummary::new(
        tok,
        "424242",
        "4242",
        domain::intent::CardBrand::Visa,
        12,
        2030,
    )?;

    let confirmed = service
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
    Ok(())
}
