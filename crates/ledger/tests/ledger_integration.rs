//! PostgreSQL integration tests for `crates/ledger` covering TC-01..TC-04,
//! lifecycle templates, balance constraints, and reporting queries.

use std::path::Path;

use domain::ids::{LedgerAccountId, LedgerJournalId, MerchantId, PaymentIntentId};
use domain::money::{
    BasisPoints, Currency, NonNegativeMinorUnits, PositiveMinorUnits, calculate_fee,
};
use ledger::{
    CaptureAmounts, EntryDirection, EntryLeg, JournalContext, JournalDraft, JournalEventType,
    JournalFilter, JournalStatus, LedgerError, build_auth_hold_journal, build_auth_release_journal,
    build_auth_void_journal, build_capture_journal, build_refund_journal, ensure_merchant_accounts,
    get_journal_with_entries, get_merchant_balances, list_account_group_balances, list_journals,
    list_merchant_entries, post_journal, post_journals, resolve_system_accounts, select_bucket,
    verify_global_trial_balance,
};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::Barrier;
use uuid::Uuid;

fn resolve_database_url() -> Result<String, Box<dyn std::error::Error>> {
    if let Ok(url) = std::env::var("DATABASE_URL")
        && !url.trim().is_empty()
    {
        return Ok(url);
    }

    let env_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env");
    let contents = std::fs::read_to_string(&env_path).map_err(|err| {
        format!(
            "DATABASE_URL is not set and failed to read {}: {err}",
            env_path.display()
        )
    })?;

    for line in contents.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("DATABASE_URL=") {
            let unquoted = value.trim().trim_matches('"').trim_matches('\'');
            if !unquoted.is_empty() {
                return Ok(unquoted.to_owned());
            }
        }
    }

    Err("DATABASE_URL not found in environment or workspace .env".into())
}

async fn connect_test_pool() -> Result<PgPool, Box<dyn std::error::Error>> {
    let url = resolve_database_url()?;
    let pool = PgPoolOptions::new()
        .max_connections(35)
        .connect(&url)
        .await?;
    Ok(pool)
}

async fn seed_test_merchant_and_intent(
    pool: &PgPool,
    merchant_id: MerchantId,
    intent_id: PaymentIntentId,
    currency: Currency,
    amount: PositiveMinorUnits,
) -> Result<(), Box<dyn std::error::Error>> {
    let slug = format!("test-merchant-{}", merchant_id.into_uuid());
    sqlx::query!(
        r#"
        INSERT INTO merchants (id, name, slug, default_currency)
        VALUES ($1, $2, $3, $4)
        "#,
        merchant_id.into_uuid(),
        "Ledger Integration Test Merchant",
        slug,
        currency.as_str()
    )
    .execute(pool)
    .await?;

    sqlx::query!(
        r#"
        INSERT INTO payment_intents (
            id, merchant_id, amount_minor, currency, capture_method, status, expires_at
        )
        VALUES ($1, $2, $3, $4, 'MANUAL', 'AUTHORIZED', now() + interval '1 day')
        "#,
        intent_id.into_uuid(),
        merchant_id.into_uuid(),
        amount.get(),
        currency.as_str()
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn fetch_account_balance(
    pool: &PgPool,
    account_id: LedgerAccountId,
) -> Result<(i64, i64, i64), Box<dyn std::error::Error>> {
    let row = sqlx::query!(
        r#"
        SELECT pending_minor, posted_minor, version
        FROM ledger_balances
        WHERE account_id = $1
        "#,
        account_id.into_uuid()
    )
    .fetch_one(pool)
    .await?;
    Ok((row.pending_minor, row.posted_minor, row.version))
}

#[tokio::test]
async fn tc01_worked_100_dollar_capture_and_full_lifecycle()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let merchant_id = MerchantId::new();
    let intent_id = PaymentIntentId::new();
    let gross = PositiveMinorUnits::new(10_000)?;
    let currency = Currency::USD;
    let provider_id = format!("test_pop_{}", Uuid::now_v7());

    seed_test_merchant_and_intent(&pool, merchant_id, intent_id, currency, gross).await?;

    // Compute canonical fees: 250 bps + 30 = 280, PoP cost: 180 bps + 10 = 190
    let fee = calculate_fee(
        gross,
        BasisPoints::new(250),
        NonNegativeMinorUnits::new(30)?,
    )?;
    let pop_cost = calculate_fee(
        gross,
        BasisPoints::new(180),
        NonNegativeMinorUnits::new(10)?,
    )?;
    assert_eq!(fee.get(), 280);
    assert_eq!(pop_cost.get(), 190);

    // 1. Auth hold
    let auth_journal_id = LedgerJournalId::new();
    let bucket = select_bucket(auth_journal_id);

    let mut tx = pool.begin().await?;
    let merch_accts = ensure_merchant_accounts(&mut tx, merchant_id, currency).await?;
    let auth_sys_accts = resolve_system_accounts(&mut tx, &provider_id, currency, bucket).await?;

    let auth_draft = build_auth_hold_journal(
        JournalContext {
            journal_id: auth_journal_id,
            idempotency_key: format!("tc01:auth:{auth_journal_id}"),
            payment_intent_id: intent_id,
            currency,
            description: "TC-01 $100 auth hold".to_owned(),
        },
        gross,
        merch_accts,
        auth_sys_accts,
    );
    post_journal(&mut tx, auth_draft).await?;
    tx.commit().await?;

    let mid_balances = get_merchant_balances(&pool, merchant_id).await?;
    let Some(usd_mid) = mid_balances.first() else {
        return Err("expected USD merchant balance row after auth hold".into());
    };
    assert_eq!(usd_mid.pending_minor, 10_000);
    assert_eq!(usd_mid.posted_minor, 0);

    // 2. Auth release + Capture atomically in one transaction
    let cap_journal_id = LedgerJournalId::new();
    let cap_bucket = select_bucket(cap_journal_id);

    let mut tx2 = pool.begin().await?;
    let cap_sys_accts =
        resolve_system_accounts(&mut tx2, &provider_id, currency, cap_bucket).await?;
    tx2.commit().await?;

    let (fee_rev_before, fee_rev_posted_before, _) =
        fetch_account_balance(&pool, cap_sys_accts.fee_revenue_id).await?;
    let (pop_cost_before, pop_cost_posted_before, _) =
        fetch_account_balance(&pool, cap_sys_accts.pop_cost_id).await?;
    let (_, acq_posted_before, _) =
        fetch_account_balance(&pool, cap_sys_accts.acq_receivable_id).await?;
    assert_eq!(fee_rev_before, 0);
    assert_eq!(pop_cost_before, 0);
    assert_eq!(acq_posted_before, 0);

    let mut tx3 = pool.begin().await?;
    let rel_journal_id = LedgerJournalId::new();
    let rel_draft = build_auth_release_journal(
        JournalContext {
            journal_id: rel_journal_id,
            idempotency_key: format!("tc01:rel:{rel_journal_id}"),
            payment_intent_id: intent_id,
            currency,
            description: "TC-01 release auth hold on capture".to_owned(),
        },
        auth_journal_id,
        gross,
        merch_accts,
        auth_sys_accts.acq_receivable_id,
    );
    post_journal(&mut tx3, rel_draft).await?;

    let cap_draft = build_capture_journal(
        JournalContext {
            journal_id: cap_journal_id,
            idempotency_key: format!("tc01:cap:{cap_journal_id}"),
            payment_intent_id: intent_id,
            currency,
            description: "TC-01 $100 capture settlement".to_owned(),
        },
        CaptureAmounts {
            gross,
            fee,
            pop_cost,
        },
        merch_accts,
        cap_sys_accts,
    )?;
    post_journal(&mut tx3, cap_draft).await?;
    tx3.commit().await?;

    // Verify exact TC-01 balances
    let (_, merch_payable_posted, _) =
        fetch_account_balance(&pool, merch_accts.payable_account_id).await?;
    let (merch_pending_after, _, _) =
        fetch_account_balance(&pool, merch_accts.pending_account_id).await?;
    let (_, fee_rev_posted_after, _) =
        fetch_account_balance(&pool, cap_sys_accts.fee_revenue_id).await?;
    let (_, pop_cost_posted_after, _) =
        fetch_account_balance(&pool, cap_sys_accts.pop_cost_id).await?;
    let (_, acq_posted_after, _) =
        fetch_account_balance(&pool, cap_sys_accts.acq_receivable_id).await?;

    assert_eq!(merch_pending_after, 0);
    assert_eq!(merch_payable_posted, 9_720);
    assert_eq!(fee_rev_posted_after - fee_rev_posted_before, 280);
    assert_eq!(pop_cost_posted_after - pop_cost_posted_before, 190);
    assert_eq!(acq_posted_after - acq_posted_before, 9_810);

    // 3. Partial refund ($40.00 = 4000) and then remaining full refund ($60.00 = 6000)
    // Proves refund works even when MERCH:PAYABLE goes slightly negative by fee (-280)
    let mut tx4 = pool.begin().await?;
    let ref1_id = LedgerJournalId::new();
    let ref1_draft = build_refund_journal(
        JournalContext {
            journal_id: ref1_id,
            idempotency_key: format!("tc01:ref1:{ref1_id}"),
            payment_intent_id: intent_id,
            currency,
            description: "TC-01 partial refund $40".to_owned(),
        },
        PositiveMinorUnits::new(4_000)?,
        merch_accts,
        cap_sys_accts.acq_receivable_id,
    );
    post_journal(&mut tx4, ref1_draft).await?;

    let ref2_id = LedgerJournalId::new();
    let ref2_draft = build_refund_journal(
        JournalContext {
            journal_id: ref2_id,
            idempotency_key: format!("tc01:ref2:{ref2_id}"),
            payment_intent_id: intent_id,
            currency,
            description: "TC-01 remaining refund $60".to_owned(),
        },
        PositiveMinorUnits::new(6_000)?,
        merch_accts,
        cap_sys_accts.acq_receivable_id,
    );
    post_journal(&mut tx4, ref2_draft).await?;
    tx4.commit().await?;

    let (_, merch_payable_after_refunds, _) =
        fetch_account_balance(&pool, merch_accts.payable_account_id).await?;
    assert_eq!(merch_payable_after_refunds, -280);

    // Verify global trial balance across all currencies = 0 variance
    let trial = verify_global_trial_balance(&pool).await?;
    assert!(!trial.is_empty());
    for row in &trial {
        assert_eq!(row.variance_minor, 0);
        assert!(row.is_balanced);
    }

    // Verify query helpers on our merchant and capture journal
    let journals = list_journals(
        &pool,
        &JournalFilter {
            merchant_id: Some(merchant_id),
            payment_intent_id: Some(intent_id),
            event_type: Some("CAPTURE".to_owned()),
            status: Some(JournalStatus::Posted),
            limit: 10,
            offset: 0,
        },
    )
    .await?;
    assert_eq!(journals.len(), 1);

    let full_journal = get_journal_with_entries(&pool, cap_journal_id).await?;
    let Some(full_journal) = full_journal else {
        return Err("expected capture journal to be returned".into());
    };
    assert_eq!(full_journal.entries.len(), 5);

    let merch_entries = list_merchant_entries(&pool, merchant_id, 20, 0).await?;
    assert_eq!(merch_entries.len(), 5); // auth + release + capture + 2 refunds

    let group_balances = list_account_group_balances(&pool, Some("USD")).await?;
    assert!(!group_balances.is_empty());

    Ok(())
}

#[tokio::test]
async fn tc02_unbalanced_draft_rejected_before_db_and_by_trigger()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let merchant_id = MerchantId::new();
    let intent_id = PaymentIntentId::new();
    seed_test_merchant_and_intent(
        &pool,
        merchant_id,
        intent_id,
        Currency::USD,
        PositiveMinorUnits::new(500)?,
    )
    .await?;

    let mut setup_tx = pool.begin().await?;
    let merch_accts = ensure_merchant_accounts(&mut setup_tx, merchant_id, Currency::USD).await?;
    let sys_accts =
        resolve_system_accounts(&mut setup_tx, "pop_sim_primary", Currency::USD, "00").await?;
    setup_tx.commit().await?;

    let mut tx = pool.begin().await?;
    let draft = JournalDraft {
        id: LedgerJournalId::new(),
        idempotency_key: format!("tc02:unbalanced:{}", Uuid::now_v7()),
        payment_intent_id: Some(intent_id),
        reverses_journal_id: None,
        event_type: JournalEventType::Capture,
        status: JournalStatus::Posted,
        description: "Unbalanced 500 vs 400".to_owned(),
        legs: vec![
            EntryLeg {
                account_id: sys_accts.acq_receivable_id,
                direction: EntryDirection::Debit,
                amount: PositiveMinorUnits::new(500)?,
                currency: Currency::USD,
            },
            EntryLeg {
                account_id: merch_accts.payable_account_id,
                direction: EntryDirection::Credit,
                amount: PositiveMinorUnits::new(400)?,
                currency: Currency::USD,
            },
        ],
    };

    let err = post_journal(&mut tx, draft).await;
    assert!(matches!(
        err,
        Err(LedgerError::UnbalancedJournal {
            currency: Currency::USD,
            debit_sum: 500,
            credit_sum: 400,
        })
    ));
    tx.rollback().await?;

    // Defense-in-depth check: bypassing Rust validation via raw SQL must be rejected at COMMIT
    // by the PostgreSQL deferred constraint trigger.
    let mut raw_tx = pool.begin().await?;
    let raw_journal_id = Uuid::now_v7();
    let raw_key = format!("tc02:raw-trigger:{}", Uuid::now_v7());
    sqlx::query!(
        r#"
        INSERT INTO ledger_journals (id, idempotency_key, event_type, status, description)
        VALUES ($1, $2, 'CAPTURE', 'POSTED', 'raw unbalanced trigger test')
        "#,
        raw_journal_id,
        raw_key
    )
    .execute(&mut *raw_tx)
    .await?;
    sqlx::query!(
        r#"
        INSERT INTO ledger_entries (id, journal_id, account_id, direction, amount_minor, currency)
        VALUES ($1, $2, $3, 'DEBIT', 500, 'USD'),
               ($4, $2, $5, 'CREDIT', 400, 'USD')
        "#,
        Uuid::now_v7(),
        raw_journal_id,
        sys_accts.acq_receivable_id.into_uuid(),
        Uuid::now_v7(),
        merch_accts.payable_account_id.into_uuid()
    )
    .execute(&mut *raw_tx)
    .await?;

    let commit_res = raw_tx.commit().await;
    assert!(
        commit_res.is_err(),
        "PostgreSQL deferred trigger must reject unbalanced journal at COMMIT"
    );

    Ok(())
}

#[tokio::test]
async fn tc03_idempotent_journal_replay_does_not_double_post()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let merchant_id = MerchantId::new();
    let intent_id = PaymentIntentId::new();
    let amount = PositiveMinorUnits::new(5_000)?;
    let provider_id = format!("test_pop_{}", Uuid::now_v7());
    seed_test_merchant_and_intent(&pool, merchant_id, intent_id, Currency::EUR, amount).await?;

    let mut setup_tx = pool.begin().await?;
    let merch_accts = ensure_merchant_accounts(&mut setup_tx, merchant_id, Currency::EUR).await?;
    let sys_accts =
        resolve_system_accounts(&mut setup_tx, &provider_id, Currency::EUR, "00").await?;
    setup_tx.commit().await?;

    let idem_key = format!("tc03:idem:{}", Uuid::now_v7());
    let first_journal_id = LedgerJournalId::new();

    let draft1 = build_auth_hold_journal(
        JournalContext {
            journal_id: first_journal_id,
            idempotency_key: idem_key.clone(),
            payment_intent_id: intent_id,
            currency: Currency::EUR,
            description: "TC-03 first posting".to_owned(),
        },
        amount,
        merch_accts,
        sys_accts,
    );

    let mut tx1 = pool.begin().await?;
    let posted_id_1 = post_journal(&mut tx1, draft1).await?;
    tx1.commit().await?;
    assert_eq!(posted_id_1, first_journal_id);

    // Replay with a different LedgerJournalId but identical idempotency_key
    let second_journal_id = LedgerJournalId::new();
    let draft2 = build_auth_hold_journal(
        JournalContext {
            journal_id: second_journal_id,
            idempotency_key: idem_key,
            payment_intent_id: intent_id,
            currency: Currency::EUR,
            description: "TC-03 duplicate replay".to_owned(),
        },
        amount,
        merch_accts,
        sys_accts,
    );

    let mut tx2 = pool.begin().await?;
    let posted_id_2 = post_journal(&mut tx2, draft2).await?;
    tx2.commit().await?;
    assert_eq!(posted_id_2, first_journal_id);

    let (pending, posted, version) =
        fetch_account_balance(&pool, merch_accts.pending_account_id).await?;
    assert_eq!(pending, 5_000);
    assert_eq!(posted, 0);
    assert_eq!(version, 1);

    Ok(())
}

#[tokio::test]
async fn tc04_concurrent_reversed_leg_postings_never_deadlock()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let run_id = Uuid::now_v7();

    // Create 4 isolated ASSET accounts with allow_negative = true so arbitrary
    // bidirectional transfers between any pair of accounts succeed cleanly.
    let mut account_ids = Vec::with_capacity(4);
    for idx in 0_u8..4_u8 {
        let acct_id = Uuid::now_v7();
        let code = format!("TEST:DEADLOCK:{run_id}:{idx}");
        let group = format!("TEST:DEADLOCK:{run_id}");
        sqlx::query!(
            r#"
            INSERT INTO ledger_accounts (
                id, merchant_id, account_group, code, account_type, currency, allow_negative
            )
            VALUES ($1, NULL, $2, $3, 'ASSET', 'USD', TRUE)
            "#,
            acct_id,
            group,
            code
        )
        .execute(&pool)
        .await?;
        sqlx::query!(
            r#"
            INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
            VALUES ($1, 0, 0, 0)
            "#,
            acct_id
        )
        .execute(&pool)
        .await?;
        account_ids.push(LedgerAccountId::from_uuid(acct_id));
    }

    let (Some(&acct_a), Some(&acct_b), Some(&acct_c), Some(&acct_d)) = (
        account_ids.first(),
        account_ids.get(1),
        account_ids.get(2),
        account_ids.get(3),
    ) else {
        return Err("expected 4 created test accounts".into());
    };

    // Spawn 30 concurrent tasks posting intersecting legs in deliberately reversed orders:
    // - Even tasks: DEBIT A (+100), CREDIT B (-100), DEBIT C (+50), CREDIT D (-50)
    // - Odd tasks:  DEBIT D (+50), CREDIT C (-50), DEBIT B (+100), CREDIT A (-100)
    // Net effect across 15 even + 15 odd tasks: every account ends at exactly 0 posted_minor
    // and version == 30, with 0 PostgreSQL deadlock errors (40P01).
    let task_count = 30_usize;
    let barrier = std::sync::Arc::new(Barrier::new(task_count));
    let mut handles = Vec::with_capacity(task_count);

    for task_idx in 0..task_count {
        let pool_cloned = pool.clone();
        let barrier_cloned = std::sync::Arc::clone(&barrier);
        let is_even = task_idx % 2 == 0;
        let handle = tokio::spawn(async move {
            let amt_100 = PositiveMinorUnits::new(100)?;
            let amt_50 = PositiveMinorUnits::new(50)?;

            let legs = if is_even {
                vec![
                    EntryLeg {
                        account_id: acct_a,
                        direction: EntryDirection::Debit,
                        amount: amt_100,
                        currency: Currency::USD,
                    },
                    EntryLeg {
                        account_id: acct_b,
                        direction: EntryDirection::Credit,
                        amount: amt_100,
                        currency: Currency::USD,
                    },
                    EntryLeg {
                        account_id: acct_c,
                        direction: EntryDirection::Debit,
                        amount: amt_50,
                        currency: Currency::USD,
                    },
                    EntryLeg {
                        account_id: acct_d,
                        direction: EntryDirection::Credit,
                        amount: amt_50,
                        currency: Currency::USD,
                    },
                ]
            } else {
                vec![
                    EntryLeg {
                        account_id: acct_d,
                        direction: EntryDirection::Debit,
                        amount: amt_50,
                        currency: Currency::USD,
                    },
                    EntryLeg {
                        account_id: acct_c,
                        direction: EntryDirection::Credit,
                        amount: amt_50,
                        currency: Currency::USD,
                    },
                    EntryLeg {
                        account_id: acct_b,
                        direction: EntryDirection::Debit,
                        amount: amt_100,
                        currency: Currency::USD,
                    },
                    EntryLeg {
                        account_id: acct_a,
                        direction: EntryDirection::Credit,
                        amount: amt_100,
                        currency: Currency::USD,
                    },
                ]
            };

            let draft = JournalDraft {
                id: LedgerJournalId::new(),
                idempotency_key: format!("tc04:{run_id}:{task_idx}"),
                payment_intent_id: None,
                reverses_journal_id: None,
                event_type: JournalEventType::ReconAdj,
                status: JournalStatus::Posted,
                description: format!("TC-04 concurrent task {task_idx}"),
                legs,
            };

            barrier_cloned.wait().await;
            let mut tx = pool_cloned.begin().await?;
            let posted_id = post_journal(&mut tx, draft).await?;
            tx.commit().await?;
            Ok::<LedgerJournalId, LedgerError>(posted_id)
        });
        handles.push(handle);
    }

    for handle in handles {
        let task_result = handle.await?;
        assert!(
            task_result.is_ok(),
            "concurrent lock-ordered posting must not deadlock or fail: {task_result:?}"
        );
    }

    for acct_id in account_ids {
        let (pending, posted, version) = fetch_account_balance(&pool, acct_id).await?;
        assert_eq!(pending, 0);
        assert_eq!(posted, 0);
        assert_eq!(version, 30);
    }

    Ok(())
}

#[tokio::test]
async fn auth_hold_void_and_insufficient_balance_checks() -> Result<(), Box<dyn std::error::Error>>
{
    let pool = connect_test_pool().await?;
    let merchant_id = MerchantId::new();
    let intent_id = PaymentIntentId::new();
    let amount = PositiveMinorUnits::new(9_000)?;
    let provider_id = format!("test_pop_{}", Uuid::now_v7());
    seed_test_merchant_and_intent(&pool, merchant_id, intent_id, Currency::GBP, amount).await?;

    let auth_id = LedgerJournalId::new();
    let bucket = select_bucket(auth_id);

    let mut tx = pool.begin().await?;
    let merch_accts = ensure_merchant_accounts(&mut tx, merchant_id, Currency::GBP).await?;
    let sys_accts = resolve_system_accounts(&mut tx, &provider_id, Currency::GBP, bucket).await?;

    let hold_draft = build_auth_hold_journal(
        JournalContext {
            journal_id: auth_id,
            idempotency_key: format!("void-test:hold:{auth_id}"),
            payment_intent_id: intent_id,
            currency: Currency::GBP,
            description: "Auth hold before void".to_owned(),
        },
        amount,
        merch_accts,
        sys_accts,
    );
    post_journal(&mut tx, hold_draft).await?;

    let void_id = LedgerJournalId::new();
    let void_draft = build_auth_void_journal(
        JournalContext {
            journal_id: void_id,
            idempotency_key: format!("void-test:void:{void_id}"),
            payment_intent_id: intent_id,
            currency: Currency::GBP,
            description: "Auth void".to_owned(),
        },
        auth_id,
        amount,
        merch_accts,
        sys_accts.acq_receivable_id,
    );
    post_journal(&mut tx, void_draft).await?;
    tx.commit().await?;

    let (pending, posted, _) = fetch_account_balance(&pool, merch_accts.pending_account_id).await?;
    assert_eq!(pending, 0);
    assert_eq!(posted, 0);

    // Attempting a duplicate void (without reusing idempotency_key) must fail with InsufficientBalance
    // because MERCH:PENDING has allow_negative = false and pending_minor == 0.
    let mut tx_over_void = pool.begin().await?;
    let over_void_id = LedgerJournalId::new();
    let over_void = build_auth_void_journal(
        JournalContext {
            journal_id: over_void_id,
            idempotency_key: format!("void-test:over:{over_void_id}"),
            payment_intent_id: intent_id,
            currency: Currency::GBP,
            description: "Over-void should fail".to_owned(),
        },
        auth_id,
        PositiveMinorUnits::new(100)?,
        merch_accts,
        sys_accts.acq_receivable_id,
    );
    let err = post_journal(&mut tx_over_void, over_void).await;
    assert!(matches!(err, Err(LedgerError::InsufficientBalance { .. })));
    tx_over_void.rollback().await?;

    // Check currency mismatch rejection
    let mut tx_mismatch = pool.begin().await?;
    let mismatch_draft = JournalDraft {
        id: LedgerJournalId::new(),
        idempotency_key: format!("mismatch:{}", Uuid::now_v7()),
        payment_intent_id: Some(intent_id),
        reverses_journal_id: None,
        event_type: JournalEventType::AuthHold,
        status: JournalStatus::Pending,
        description: "Currency mismatch test".to_owned(),
        legs: vec![
            EntryLeg {
                account_id: sys_accts.acq_receivable_id,
                direction: EntryDirection::Debit,
                amount: PositiveMinorUnits::new(100)?,
                currency: Currency::USD,
            },
            EntryLeg {
                account_id: merch_accts.pending_account_id,
                direction: EntryDirection::Credit,
                amount: PositiveMinorUnits::new(100)?,
                currency: Currency::USD,
            },
        ],
    };
    let mismatch_err = post_journal(&mut tx_mismatch, mismatch_draft).await;
    assert!(matches!(
        mismatch_err,
        Err(LedgerError::CurrencyMismatch { .. })
    ));
    tx_mismatch.rollback().await?;

    // Check AccountNotFound rejection
    let mut tx_missing = pool.begin().await?;
    let missing_acct = LedgerAccountId::new();
    let missing_draft = JournalDraft {
        id: LedgerJournalId::new(),
        idempotency_key: format!("missing:{}", Uuid::now_v7()),
        payment_intent_id: Some(intent_id),
        reverses_journal_id: None,
        event_type: JournalEventType::AuthHold,
        status: JournalStatus::Pending,
        description: "Missing account test".to_owned(),
        legs: vec![
            EntryLeg {
                account_id: missing_acct,
                direction: EntryDirection::Debit,
                amount: PositiveMinorUnits::new(100)?,
                currency: Currency::GBP,
            },
            EntryLeg {
                account_id: merch_accts.pending_account_id,
                direction: EntryDirection::Credit,
                amount: PositiveMinorUnits::new(100)?,
                currency: Currency::GBP,
            },
        ],
    };
    let missing_err = post_journal(&mut tx_missing, missing_draft).await;
    assert!(matches!(
        missing_err,
        Err(LedgerError::AccountNotFound { .. })
    ));
    tx_missing.rollback().await?;

    Ok(())
}

#[tokio::test]
async fn concurrent_resolve_system_accounts_and_post_never_deadlock()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let merchant_id = MerchantId::new();
    let intent_id = PaymentIntentId::new();
    seed_test_merchant_and_intent(
        &pool,
        merchant_id,
        intent_id,
        Currency::USD,
        PositiveMinorUnits::new(10_000)?,
    )
    .await?;

    // Warm up accounts once, then hammer concurrent resolve_system_accounts + post_journal
    let mut setup_tx = pool.begin().await?;
    let _ = ensure_merchant_accounts(&mut setup_tx, merchant_id, Currency::USD).await?;
    let _ = resolve_system_accounts(&mut setup_tx, "pop_sim_primary", Currency::USD, "00").await?;
    let _ = resolve_system_accounts(&mut setup_tx, "pop_sim_primary", Currency::USD, "01").await?;
    setup_tx.commit().await?;

    let task_count = 20_usize;
    let barrier = std::sync::Arc::new(Barrier::new(task_count));
    let mut handles = Vec::with_capacity(task_count);

    for idx in 0..task_count {
        let pool_cloned = pool.clone();
        let barrier_cloned = std::sync::Arc::clone(&barrier);
        let handle = tokio::spawn(async move {
            let bucket = if idx % 2 == 0 { "00" } else { "01" };
            barrier_cloned.wait().await;

            let mut tx = pool_cloned.begin().await?;
            let merch = ensure_merchant_accounts(&mut tx, merchant_id, Currency::USD).await?;
            let sys =
                resolve_system_accounts(&mut tx, "pop_sim_primary", Currency::USD, bucket).await?;

            let journal_id = LedgerJournalId::new();
            let draft = build_capture_journal(
                JournalContext {
                    journal_id,
                    idempotency_key: format!("concurrent-ensure:{idx}:{journal_id}"),
                    payment_intent_id: intent_id,
                    currency: Currency::USD,
                    description: "Concurrent ensure_account + post_journal".to_owned(),
                },
                CaptureAmounts {
                    gross: PositiveMinorUnits::new(1_000)?,
                    fee: NonNegativeMinorUnits::new(50)?,
                    pop_cost: NonNegativeMinorUnits::new(20)?,
                },
                merch,
                sys,
            )?;
            let _ = post_journal(&mut tx, draft).await?;
            tx.commit().await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        handles.push(handle);
    }

    for handle in handles {
        let joined = handle.await?;
        assert!(joined.is_ok(), "concurrent task failed: {joined:?}");
    }

    Ok(())
}

#[tokio::test]
async fn concurrent_multi_journal_post_journals_zero_deadlocks()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = connect_test_pool().await?;
    let merchant_id = MerchantId::new();
    let intent_id = PaymentIntentId::new();
    seed_test_merchant_and_intent(
        &pool,
        merchant_id,
        intent_id,
        Currency::AED,
        PositiveMinorUnits::new(10_000)?,
    )
    .await?;

    let mut setup_tx = pool.begin().await?;
    let _ = ensure_merchant_accounts(&mut setup_tx, merchant_id, Currency::AED).await?;
    for bucket in ["00", "01", "02", "03"] {
        let _ = resolve_system_accounts(&mut setup_tx, "pop_sim_primary", Currency::AED, bucket)
            .await?;
    }
    setup_tx.commit().await?;

    let task_count = 24_usize;
    let barrier = std::sync::Arc::new(Barrier::new(task_count));
    let mut handles = Vec::with_capacity(task_count);

    for idx in 0..task_count {
        let pool_cloned = pool.clone();
        let barrier_cloned = std::sync::Arc::clone(&barrier);
        let handle = tokio::spawn(async move {
            let hold_bucket = match idx % 4 {
                0 => "00",
                1 => "01",
                2 => "02",
                _ => "03",
            };
            let cap_bucket = match (idx + 1) % 4 {
                0 => "00",
                1 => "01",
                2 => "02",
                _ => "03",
            };
            barrier_cloned.wait().await;

            let mut tx = pool_cloned.begin().await?;
            let merch = ensure_merchant_accounts(&mut tx, merchant_id, Currency::AED).await?;
            let hold_sys =
                resolve_system_accounts(&mut tx, "pop_sim_primary", Currency::AED, hold_bucket)
                    .await?;
            let cap_sys =
                resolve_system_accounts(&mut tx, "pop_sim_primary", Currency::AED, cap_bucket)
                    .await?;

            let amount = PositiveMinorUnits::new(2_500)?;
            let hold_id = LedgerJournalId::new();
            let hold_draft = build_auth_hold_journal(
                JournalContext {
                    journal_id: hold_id,
                    idempotency_key: format!("multi-lock:hold:{idx}:{hold_id}"),
                    payment_intent_id: intent_id,
                    currency: Currency::AED,
                    description: "Concurrent multi-journal hold".to_owned(),
                },
                amount,
                merch,
                hold_sys,
            );

            let release_id = LedgerJournalId::new();
            let release_draft = build_auth_release_journal(
                JournalContext {
                    journal_id: release_id,
                    idempotency_key: format!("multi-lock:release:{idx}:{release_id}"),
                    payment_intent_id: intent_id,
                    currency: Currency::AED,
                    description: "Concurrent multi-journal release".to_owned(),
                },
                hold_id,
                amount,
                merch,
                hold_sys.acq_receivable_id,
            );

            let cap_id = LedgerJournalId::new();
            let cap_draft = build_capture_journal(
                JournalContext {
                    journal_id: cap_id,
                    idempotency_key: format!("multi-lock:cap:{idx}:{cap_id}"),
                    payment_intent_id: intent_id,
                    currency: Currency::AED,
                    description: "Concurrent multi-journal capture".to_owned(),
                },
                CaptureAmounts {
                    gross: amount,
                    fee: NonNegativeMinorUnits::new(93)?,
                    pop_cost: NonNegativeMinorUnits::new(55)?,
                },
                merch,
                cap_sys,
            )?;

            let posted = post_journals(&mut tx, vec![hold_draft, release_draft, cap_draft]).await?;
            assert_eq!(posted.len(), 3);
            tx.commit().await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        handles.push(handle);
    }

    for handle in handles {
        let joined = handle.await?;
        assert!(
            joined.is_ok(),
            "concurrent post_journals task failed: {joined:?}"
        );
    }

    let tb = verify_global_trial_balance(&pool).await?;
    assert!(!tb.is_empty());
    for row in tb {
        assert_eq!(
            row.variance_minor, 0,
            "currency {} imbalanced",
            row.currency
        );
    }

    Ok(())
}
