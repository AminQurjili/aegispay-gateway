//! Database integration tests for `crates/storage` covering TC-01..TC-04 and repository contracts.

use std::collections::HashSet;
use std::time::Duration;

use sqlx::PgPool;
use time::{Duration as TimeDuration, OffsetDateTime};
use uuid::Uuid;

use domain::connector::CanonicalDeclineCode;
use domain::ids::{
    ApiKeyId, MerchantId, OutboxEventId, PaymentAttemptId, PaymentIntentId, RefundId, UserId,
    VaultTokenId, WebhookEndpointId,
};
use domain::intent::{
    CaptureMethod, CardBrand, CardSummary, HydratedIntent, NewPaymentIntent, PaymentIntent,
    PaymentIntentStatus,
};
use domain::money::{Currency, PositiveMinorUnits};
use domain::secrets::Redacted;
use storage::StorageError;
use storage::audit::{AuditEntry, AuditLogFilter, append_audit_log, list_audit_logs};
use storage::auth::{
    NewApiKey, NewUser, UserRole, create_api_key, create_user, find_user_by_email, find_user_by_id,
    list_api_keys_for_merchant, lookup_api_key_by_hash, revoke_api_key, sha256_bytes,
};
use storage::idempotency::{
    IdempotencyState, advance_recovery_point, begin_idempotent_request,
    complete_idempotent_request, hash_request_payload, mark_failed_retryable,
};
use storage::merchants::{
    MerchantStatus, NewMerchant, UpdateMerchantConfig, create_merchant, get_merchant,
    update_merchant_config,
};
use storage::outbox::{
    OutboxStatus, claim_pending_events, enqueue_event, mark_dead_letter, mark_delivered,
    requeue_for_manual_replay, schedule_retry,
};
use storage::payments::{
    NewPaymentAttempt, NewRefund, PaymentAttemptStatus, PaymentIntentFilter, RefundStatus,
    UpdatePaymentAttempt, insert_attempt, insert_intent, insert_refund, list_attempts_for_intent,
    list_intents_filtered, list_refunds_for_intent, list_unknown_pending_recon, load_attempt_by_id,
    load_intent_by_id, load_intent_for_merchant, sum_succeeded_refunds, update_attempt,
    update_intent_optimistic, update_refund_status,
};
use storage::pops::{list_all_pops, list_enabled_pops_for_currency};
use storage::webhooks::{
    NewWebhookDelivery, NewWebhookEndpoint, create_endpoint, get_delivery_for_merchant,
    list_active_endpoints_for_merchant_event, list_deliveries_for_merchant,
    list_endpoints_for_merchant, record_delivery, toggle_endpoint,
};

async fn test_pool() -> Result<PgPool, Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://aegis:DEV_ONLY_aegis_pg_password_2026@localhost:5432/aegispay".to_owned()
    });
    let pool = storage::create_pg_pool(&url, 16).await?;
    Ok(pool)
}

async fn create_test_merchant(
    pool: &PgPool,
    label: &str,
) -> Result<MerchantId, Box<dyn std::error::Error>> {
    let suffix = Uuid::now_v7();
    let merchant = create_merchant(
        pool,
        &NewMerchant {
            id: None,
            name: format!("Test Merchant {label}"),
            slug: format!("test-{label}-{suffix}"),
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

fn sample_card() -> Result<CardSummary, Box<dyn std::error::Error>> {
    let token_id = VaultTokenId::parse("tok_0193a8f2b1c470008000000000000001")?;
    let card = CardSummary::new(token_id, "424242", "4242", CardBrand::Visa, 12, 2030)?;
    Ok(card)
}

fn sample_created_intent(
    merchant_id: MerchantId,
    amount: i64,
    email: Option<&str>,
) -> Result<PaymentIntent<domain::intent::Created>, Box<dyn std::error::Error>> {
    let now = OffsetDateTime::now_utc();
    Ok(PaymentIntent::new(NewPaymentIntent {
        id: PaymentIntentId::new(),
        merchant_id,
        amount: PositiveMinorUnits::new(amount)?,
        currency: Currency::USD,
        capture_method: CaptureMethod::Automatic,
        customer_email: email.map(str::to_owned),
        description: Some("Integration test order".to_owned()),
        metadata: serde_json::json!({"test": true}),
        expires_at: now + TimeDuration::minutes(30),
        created_at: now,
    }))
}

#[tokio::test]
async fn tc01_idempotency_lifecycle_and_concurrency() -> Result<(), Box<dyn std::error::Error>> {
    let pool = test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "idem").await?;
    let key = format!("idem_{}", Uuid::now_v7());
    let endpoint = "/v1/payment_intents";
    let hash1 = hash_request_payload(br#"{"amount":1000,"currency":"USD"}"#);
    let hash2 = hash_request_payload(br#"{"amount":2000,"currency":"USD"}"#);

    let first = begin_idempotent_request(&pool, merchant_id, endpoint, &key, &hash1, 30).await?;
    assert_eq!(first, IdempotencyState::AcquiredNew);

    let conflict = begin_idempotent_request(&pool, merchant_id, endpoint, &key, &hash1, 30).await?;
    assert_eq!(conflict, IdempotencyState::InProgressConflict);

    let mismatch = begin_idempotent_request(&pool, merchant_id, endpoint, &key, &hash2, 30).await?;
    assert_eq!(mismatch, IdempotencyState::PayloadHashMismatch);

    advance_recovery_point(&pool, merchant_id, endpoint, &key, "intent_created").await?;

    let mut tx = pool.begin().await?;
    let cached_body = serde_json::json!({"id": "pi_test_01", "status": "CREATED"});
    complete_idempotent_request(
        &mut tx,
        merchant_id,
        endpoint,
        &key,
        201,
        cached_body.clone(),
    )
    .await?;
    tx.commit().await?;

    let replay = begin_idempotent_request(&pool, merchant_id, endpoint, &key, &hash1, 30).await?;
    assert_eq!(
        replay,
        IdempotencyState::ReplayCompleted {
            status_code: 201,
            body: cached_body,
        }
    );

    // Retryable failure and stale lock recovery
    let retry_key = format!("idem_retry_{}", Uuid::now_v7());
    assert_eq!(
        begin_idempotent_request(&pool, merchant_id, endpoint, &retry_key, &hash1, 30).await?,
        IdempotencyState::AcquiredNew
    );
    mark_failed_retryable(&pool, merchant_id, endpoint, &retry_key).await?;
    assert_eq!(
        begin_idempotent_request(&pool, merchant_id, endpoint, &retry_key, &hash1, 1).await?,
        IdempotencyState::AcquiredNew
    );
    advance_recovery_point(
        &pool,
        merchant_id,
        endpoint,
        &retry_key,
        "step_before_crash",
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(1_150)).await;
    assert_eq!(
        begin_idempotent_request(&pool, merchant_id, endpoint, &retry_key, &hash1, 30).await?,
        IdempotencyState::RecoveredStaleLock {
            recovery_point: Some("step_before_crash".to_owned()),
        }
    );

    // 10-way concurrent race on fresh key -> strictly 1 AcquiredNew, 9 InProgressConflict
    let race_key = format!("idem_race_{}", Uuid::now_v7());
    let mut handles = Vec::with_capacity(10);
    for _ in 0..10 {
        let pool_c = pool.clone();
        let key_c = race_key.clone();
        handles.push(tokio::spawn(async move {
            begin_idempotent_request(&pool_c, merchant_id, endpoint, &key_c, &hash1, 30).await
        }));
    }

    let mut acquired_count = 0usize;
    let mut conflict_count = 0usize;
    for handle in handles {
        match handle.await?? {
            IdempotencyState::AcquiredNew => acquired_count += 1,
            IdempotencyState::InProgressConflict => conflict_count += 1,
            other => return Err(format!("unexpected race outcome: {other:?}").into()),
        }
    }
    assert_eq!(acquired_count, 1);
    assert_eq!(conflict_count, 9);

    Ok(())
}

#[tokio::test]
async fn tc02_optimistic_concurrency_on_payment_intents() -> Result<(), Box<dyn std::error::Error>>
{
    let pool = test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "occ").await?;
    let intent = sample_created_intent(merchant_id, 10_000, Some("buyer@acme.local"))?;
    let secret_hash = sha256_bytes(b"cs_test_secret_001");

    let mut tx_init = pool.begin().await?;
    insert_intent(&mut tx_init, &intent, &secret_hash).await?;
    tx_init.commit().await?;

    let row_a = load_intent_for_merchant(&pool, intent.id(), merchant_id)
        .await?
        .ok_or("expected intent row A")?;
    let row_b = load_intent_for_merchant(&pool, intent.id(), merchant_id)
        .await?
        .ok_or("expected intent row B")?;

    let HydratedIntent::Created(created_a) = row_a.to_hydrated()? else {
        return Err("expected Created state for handle A".into());
    };
    let HydratedIntent::Created(created_b) = row_b.to_hydrated()? else {
        return Err("expected Created state for handle B".into());
    };

    let now = OffsetDateTime::now_utc();
    let card = sample_card()?;
    let auth_a = created_a.start_authorization(card.clone(), now);
    let auth_b = created_b.start_authorization(card, now);

    // Handle A updates version 1 -> 2 cleanly
    let mut tx_a = pool.begin().await?;
    update_intent_optimistic(
        &mut tx_a,
        &auth_a.to_snapshot(),
        PaymentIntentStatus::Authorizing,
        None,
    )
    .await?;
    tx_a.commit().await?;

    // Handle B holds stale version=1 -> fails with ConcurrencyConflict
    let mut tx_b = pool.begin().await?;
    let err = update_intent_optimistic(
        &mut tx_b,
        &auth_b.to_snapshot(),
        PaymentIntentStatus::Authorizing,
        None,
    )
    .await;
    assert_eq!(err, Err(StorageError::ConcurrencyConflict));
    tx_b.rollback().await?;

    let reloaded = load_intent_by_id(&pool, intent.id())
        .await?
        .ok_or("expected reloaded intent")?;
    assert_eq!(reloaded.version, 2);
    assert_eq!(reloaded.status, PaymentIntentStatus::Authorizing);
    assert!(reloaded.card.is_some());

    Ok(())
}

#[tokio::test]
async fn tc03_tenant_isolation_anti_idor() -> Result<(), Box<dyn std::error::Error>> {
    let pool = test_pool().await?;
    let merchant_a = create_test_merchant(&pool, "tenant-a").await?;
    let merchant_b = create_test_merchant(&pool, "tenant-b").await?;
    let intent = sample_created_intent(merchant_a, 5_000, Some("tenant-a@example.com"))?;
    let secret_hash = sha256_bytes(b"cs_test_secret_idor");

    let mut tx = pool.begin().await?;
    insert_intent(&mut tx, &intent, &secret_hash).await?;
    let event_id = enqueue_event(
        &mut tx,
        merchant_a,
        "payment_intent.created",
        intent.id().into_uuid(),
        serde_json::json!({"intent_id": intent.id()}),
    )
    .await?;
    tx.commit().await?;

    // Merchant B must NOT see Merchant A's PaymentIntent
    let cross_tenant = load_intent_for_merchant(&pool, intent.id(), merchant_b).await?;
    assert!(cross_tenant.is_none());

    // Merchant A sees its own PaymentIntent
    let own = load_intent_for_merchant(&pool, intent.id(), merchant_a).await?;
    assert!(own.is_some());

    // Merchant B cannot toggle Merchant A's webhook endpoint
    let endpoint = create_endpoint(
        &pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id: merchant_a,
            url: "https://merchant-a.example.com/hook".to_owned(),
            signing_secret_encrypted: Redacted::new("whsec_secret_a".to_owned()),
            enabled_events: vec!["*".to_owned()],
            is_active: true,
        },
    )
    .await?;
    assert_eq!(
        toggle_endpoint(&pool, merchant_b, endpoint.id, false).await,
        Err(StorageError::NotFound)
    );

    // Merchant B cannot read Merchant A's webhook delivery
    let delivery = record_delivery(
        &pool,
        &NewWebhookDelivery {
            id: None,
            outbox_event_id: event_id,
            webhook_endpoint_id: endpoint.id,
            attempt_number: 1,
            http_status: Some(200),
            response_body_excerpt: Some("ok".to_owned()),
            latency_ms: Some(12),
            succeeded: true,
            error_message: None,
        },
    )
    .await?;
    assert!(
        get_delivery_for_merchant(&pool, merchant_b, delivery.id)
            .await?
            .is_none()
    );
    assert!(
        get_delivery_for_merchant(&pool, merchant_a, delivery.id)
            .await?
            .is_some()
    );

    // Merchant B cannot revoke Merchant A's API key
    let raw_key = format!("sk_test_{}", Uuid::now_v7());
    let api_key = create_api_key(
        &pool,
        &NewApiKey {
            id: None,
            merchant_id: merchant_a,
            name: "Tenant A Key".to_owned(),
            key_prefix: "sk_test_".to_owned(),
            key_hash: Redacted::new(sha256_bytes(raw_key.as_bytes()).to_vec()),
            scopes: vec!["payments:read".to_owned()],
        },
    )
    .await?;
    assert_eq!(
        revoke_api_key(&pool, merchant_b, api_key.id).await,
        Err(StorageError::NotFound)
    );

    // Merchant B cannot replay Merchant A's outbox event
    assert_eq!(
        requeue_for_manual_replay(&pool, merchant_b, event_id).await,
        Err(StorageError::NotFound)
    );

    // Prevent unused import warnings while verifying ID types
    let _: OutboxEventId = event_id;
    let _: WebhookEndpointId = endpoint.id;
    let _: ApiKeyId = api_key.id;

    Ok(())
}

#[tokio::test]
async fn tc04_outbox_skip_locked_disjoint_claims() -> Result<(), Box<dyn std::error::Error>> {
    let pool = test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "outbox").await?;

    // Drain any pre-existing pending events from prior test runs so claims are deterministic
    loop {
        let drained = claim_pending_events(&pool, 500).await?;
        if drained.is_empty() {
            break;
        }
        for evt in drained {
            mark_delivered(&pool, evt.id).await?;
        }
    }

    let mut tx = pool.begin().await?;
    let mut created_ids = HashSet::new();
    for idx in 0..4 {
        let id = enqueue_event(
            &mut tx,
            merchant_id,
            "payment_intent.succeeded",
            Uuid::now_v7(),
            serde_json::json!({ "seq": idx }),
        )
        .await?;
        created_ids.insert(id);
    }
    tx.commit().await?;

    let (claim_a, claim_b) = tokio::join!(
        claim_pending_events(&pool, 2),
        claim_pending_events(&pool, 2)
    );
    let batch_a = claim_a?;
    let batch_b = claim_b?;

    let ids_a: HashSet<OutboxEventId> = batch_a.iter().map(|e| e.id).collect();
    let ids_b: HashSet<OutboxEventId> = batch_b.iter().map(|e| e.id).collect();

    assert_eq!(ids_a.intersection(&ids_b).count(), 0);
    for evt in batch_a.iter().chain(batch_b.iter()) {
        assert_eq!(evt.status, OutboxStatus::Processing);
    }

    let mut claimed_all: HashSet<OutboxEventId> = ids_a.union(&ids_b).copied().collect();
    // Claim any remaining events if a concurrent test inserted one or batch split unevenly
    let rest = claim_pending_events(&pool, 10).await?;
    for evt in rest {
        assert!(
            !claimed_all.contains(&evt.id),
            "event claimed twice across workers"
        );
        claimed_all.insert(evt.id);
    }

    for id in &created_ids {
        assert!(claimed_all.contains(id));
    }

    // Exercise retry -> dead-letter -> manual replay -> delivered lifecycle
    let Some(&first_id) = created_ids.iter().next() else {
        return Err("expected at least one outbox event".into());
    };
    schedule_retry(
        &pool,
        first_id,
        1,
        OffsetDateTime::now_utc() + TimeDuration::minutes(5),
        "HTTP 503",
    )
    .await?;
    mark_dead_letter(&pool, first_id, "max attempts exceeded").await?;
    requeue_for_manual_replay(&pool, merchant_id, first_id).await?;
    mark_delivered(&pool, first_id).await?;

    Ok(())
}

#[tokio::test]
async fn tc05_repositories_and_safe_error_mapping() -> Result<(), Box<dyn std::error::Error>> {
    let pool = test_pool().await?;
    let merchant_id = create_test_merchant(&pool, "repos").await?;

    // Merchant update & lookup
    let updated = update_merchant_config(
        &pool,
        merchant_id,
        &UpdateMerchantConfig {
            fee_bps: Some(290),
            fee_fixed_minor: Some(35),
            status: None,
            auto_failover_enabled: Some(false),
        },
    )
    .await?;
    assert_eq!(updated.fee_bps, 290);
    assert_eq!(updated.fee_fixed_minor, 35);
    assert!(!updated.auto_failover_enabled);
    assert!(get_merchant(&pool, merchant_id).await?.is_some());

    // Safe error mapping on duplicate slug
    let dup_err = create_merchant(
        &pool,
        &NewMerchant {
            id: None,
            name: "Dup".to_owned(),
            slug: updated.slug.clone(),
            status: MerchantStatus::Active,
            default_currency: Currency::USD,
            fee_bps: 250,
            fee_fixed_minor: 30,
            auto_failover_enabled: true,
        },
    )
    .await;
    assert_eq!(dup_err, Err(StorageError::UniqueViolation));
    if let Err(err) = dup_err {
        let msg = err.to_string();
        assert!(!msg.contains("merchants_slug_key"));
        assert!(!msg.contains("sqlx"));
    }

    // PoPs query (works even if pop_configs is empty or seeded)
    let _ = list_all_pops(&pool).await?;
    let _ = list_enabled_pops_for_currency(&pool, Currency::USD).await?;

    // Intent -> Attempt -> Capture -> Refund -> Filtered list -> Recon list
    let intent = sample_created_intent(merchant_id, 12_000, Some("alice@acme.local"))?;
    let mut tx = pool.begin().await?;
    insert_intent(&mut tx, &intent, &sha256_bytes(b"secret_repo")).await?;
    tx.commit().await?;

    let attempt = insert_attempt(
        &pool,
        &NewPaymentAttempt {
            id: None,
            payment_intent_id: intent.id(),
            attempt_number: 1,
            provider_id: "pop_sim_primary".to_owned(),
        },
    )
    .await?;
    update_attempt(
        &pool,
        &UpdatePaymentAttempt {
            id: attempt.id,
            status: PaymentAttemptStatus::Captured,
            pop_reference: Some("sim_ref_123".to_owned()),
            auth_code: Some("AUTH01".to_owned()),
            canonical_decline_code: None,
            raw_provider_code: None,
            latency_ms: Some(42),
        },
    )
    .await?;
    let loaded_attempt = load_attempt_by_id(&pool, attempt.id)
        .await?
        .ok_or("expected attempt")?;
    assert_eq!(loaded_attempt.status, PaymentAttemptStatus::Captured);
    assert_eq!(list_attempts_for_intent(&pool, intent.id()).await?.len(), 1);

    let now = OffsetDateTime::now_utc();
    let card = sample_card()?;
    let authorizing = intent.start_authorization(card, now);
    let mut tx_auth = pool.begin().await?;
    update_intent_optimistic(
        &mut tx_auth,
        &authorizing.to_snapshot(),
        PaymentIntentStatus::Authorizing,
        None,
    )
    .await?;
    tx_auth.commit().await?;

    let captured = authorizing.capture_immediately(now);
    let mut tx_cap = pool.begin().await?;
    update_intent_optimistic(
        &mut tx_cap,
        &captured.to_snapshot(),
        PaymentIntentStatus::Captured,
        None,
    )
    .await?;
    tx_cap.commit().await?;

    let refund = insert_refund(
        &pool,
        &NewRefund {
            id: None,
            payment_intent_id: captured.id(),
            merchant_id,
            amount: PositiveMinorUnits::new(4_000)?,
            currency: Currency::USD,
            status: RefundStatus::Pending,
            reason: Some("customer_request".to_owned()),
            pop_reference: None,
        },
    )
    .await?;
    update_refund_status(&pool, refund.id, RefundStatus::Succeeded, Some("re_123")).await?;
    assert_eq!(
        sum_succeeded_refunds(&pool, captured.id()).await?.get(),
        4_000
    );
    assert_eq!(
        list_refunds_for_intent(&pool, captured.id()).await?.len(),
        1
    );

    let filtered = list_intents_filtered(
        &pool,
        &PaymentIntentFilter {
            merchant_id: Some(merchant_id),
            status: Some(PaymentIntentStatus::Captured),
            currency: Some(Currency::USD),
            provider_id: Some("pop_sim_primary".to_owned()),
            search: Some("4242".to_owned()),
            limit: 10,
            offset: 0,
        },
    )
    .await?;
    assert_eq!(filtered.len(), 1);
    let first_filtered = filtered.first().ok_or("expected filtered intent")?;
    assert_eq!(first_filtered.id, captured.id());

    // Recon query on an UnknownPendingRecon intent
    let recon_intent = sample_created_intent(merchant_id, 3_000, None)?;
    let mut tx_r1 = pool.begin().await?;
    insert_intent(&mut tx_r1, &recon_intent, &sha256_bytes(b"secret_recon")).await?;
    tx_r1.commit().await?;
    let recon_auth =
        recon_intent.start_authorization(sample_card()?, now - TimeDuration::seconds(20));
    let mut tx_r2 = pool.begin().await?;
    update_intent_optimistic(
        &mut tx_r2,
        &recon_auth.to_snapshot(),
        PaymentIntentStatus::Authorizing,
        None,
    )
    .await?;
    tx_r2.commit().await?;
    let unknown = recon_auth.mark_unknown_pending_recon(now - TimeDuration::seconds(15));
    let mut tx_r3 = pool.begin().await?;
    update_intent_optimistic(
        &mut tx_r3,
        &unknown.to_snapshot(),
        PaymentIntentStatus::UnknownPendingRecon,
        None,
    )
    .await?;
    tx_r3.commit().await?;
    let recon_list = list_unknown_pending_recon(&pool, 5, 50).await?;
    assert!(recon_list.iter().any(|r| r.id == unknown.id()));

    // Auth & secret redaction checks
    let raw_api_key = format!("sk_test_live_{}", Uuid::now_v7());
    let digest = sha256_bytes(raw_api_key.as_bytes());
    let created_key = create_api_key(
        &pool,
        &NewApiKey {
            id: None,
            merchant_id,
            name: "Primary".to_owned(),
            key_prefix: "sk_test_live_".to_owned(),
            key_hash: Redacted::new(digest.to_vec()),
            scopes: vec!["payments:read".to_owned(), "payments:write".to_owned()],
        },
    )
    .await?;
    let principal = lookup_api_key_by_hash(&pool, &digest)
        .await?
        .ok_or("expected active api key")?;
    assert_eq!(principal.merchant_id, merchant_id);
    assert_eq!(
        list_api_keys_for_merchant(&pool, merchant_id).await?.len(),
        1
    );
    revoke_api_key(&pool, merchant_id, created_key.id).await?;
    assert!(lookup_api_key_by_hash(&pool, &digest).await?.is_none());

    let user_email = format!("owner-{}@acme.local", Uuid::now_v7());
    let user = create_user(
        &pool,
        &NewUser {
            id: None,
            merchant_id: Some(merchant_id),
            email: user_email.clone(),
            password_hash: Redacted::new("$argon2id$v=19$m=19456,t=2,p=1$fakehash".to_owned()),
            role: UserRole::MerchantOwner,
            is_active: true,
        },
    )
    .await?;
    assert!(!format!("{user:?}").contains("fakehash"));
    assert!(find_user_by_email(&pool, &user_email).await?.is_some());
    assert!(find_user_by_id(&pool, user.id).await?.is_some());

    // Webhooks list checks
    let ep = create_endpoint(
        &pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id,
            url: "https://example.com/webhooks".to_owned(),
            signing_secret_encrypted: Redacted::new("whsec_super_secret".to_owned()),
            enabled_events: vec!["payment_intent.succeeded".to_owned()],
            is_active: true,
        },
    )
    .await?;
    assert!(!format!("{ep:?}").contains("whsec_super_secret"));
    assert_eq!(
        list_active_endpoints_for_merchant_event(&pool, merchant_id, "payment_intent.succeeded")
            .await?
            .len(),
        1
    );
    assert_eq!(
        list_endpoints_for_merchant(&pool, merchant_id).await?.len(),
        1
    );
    let _ = list_deliveries_for_merchant(&pool, merchant_id, 20, 0).await?;

    // Audit log append & query
    let audit_id = append_audit_log(
        &pool,
        &AuditEntry {
            actor_user_id: Some(user.id),
            actor_role: "SUPER_ADMIN".to_owned(),
            actor_ip: Some("127.0.0.1".to_owned()),
            actor_user_agent: Some("storage-integration-test".to_owned()),
            action: "merchant.config_updated".to_owned(),
            resource_type: "merchant".to_owned(),
            resource_id: Some(merchant_id.to_string()),
            diff: serde_json::json!({"fee_bps": [250, 290]}),
        },
    )
    .await?;
    let logs = list_audit_logs(
        &pool,
        &AuditLogFilter {
            actor_user_id: Some(user.id),
            action: Some("merchant.config_updated".to_owned()),
            resource_type: Some("merchant".to_owned()),
            resource_id: Some(merchant_id.to_string()),
            limit: 10,
            offset: 0,
        },
    )
    .await?;
    assert!(logs.iter().any(|l| l.id == audit_id));

    // Keep unused imports clean
    let _: PaymentAttemptId = attempt.id;
    let _: RefundId = refund.id;
    let _: UserId = user.id;
    let _: CanonicalDeclineCode = CanonicalDeclineCode::Unknown;

    Ok(())
}
