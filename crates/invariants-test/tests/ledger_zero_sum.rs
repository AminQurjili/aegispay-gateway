//! Property-based double-entry financial invariant suite (`PROPTEST_CASES=500`).

use std::sync::Arc;

use domain::connector::{
    AuthRequest, BoxFuture, CaptureRequest, ConnectorError, ConnectorOutcome, InquiryOutcome,
    InquiryRequest, ProcessorConnector, RefundRequest, VoidRequest,
};
use domain::ids::{MerchantId, VaultTokenId};
use domain::intent::{CaptureMethod, CardBrand, CardSummary, PaymentIntentStatus};
use domain::money::{Currency, PositiveMinorUnits};
use invariants_test::{EphemeralPostgresDb, create_merchant_with_api_key};
use pop_simulator::{PROVIDER_BACKUP, PROVIDER_PRIMARY};
use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, TestCaseError, TestRunner};
use routing::{
    CaptureIntentInput, CircuitBreakerRegistry, ConfirmIntentInput, CreateIntentInput,
    CreateRefundInput, PaymentService, PaymentServiceError, PoPRouter, PopRegistry,
    VoidIntentInput,
};
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug, Clone)]
struct InstantPopConnector {
    provider_id: &'static str,
}

impl InstantPopConnector {
    const fn new(provider_id: &'static str) -> Self {
        Self { provider_id }
    }
}

impl ProcessorConnector for InstantPopConnector {
    fn provider_id(&self) -> &str {
        self.provider_id
    }

    fn authorize<'a>(
        &'a self,
        req: &'a AuthRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            let pop_reference = format!("inv_auth_{}", req.attempt_id.into_uuid().simple());
            let auth_code = Some("INV001".to_owned());
            match req.capture_method {
                CaptureMethod::Automatic => Ok(ConnectorOutcome::Captured {
                    pop_reference,
                    auth_code,
                    latency_ms: 1,
                }),
                CaptureMethod::Manual => Ok(ConnectorOutcome::Authorized {
                    pop_reference,
                    auth_code,
                    latency_ms: 1,
                }),
            }
        })
    }

    fn capture<'a>(
        &'a self,
        req: &'a CaptureRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            Ok(ConnectorOutcome::Captured {
                pop_reference: req.pop_reference.clone(),
                auth_code: Some("INV002".to_owned()),
                latency_ms: 1,
            })
        })
    }

    fn void<'a>(
        &'a self,
        req: &'a VoidRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            Ok(ConnectorOutcome::Voided {
                pop_reference: req.pop_reference.clone(),
                latency_ms: 1,
            })
        })
    }

    fn refund<'a>(
        &'a self,
        req: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            Ok(ConnectorOutcome::Refunded {
                pop_reference: format!("inv_ref_{}", req.refund_id.into_uuid().simple()),
                latency_ms: 1,
            })
        })
    }

    fn inquiry<'a>(
        &'a self,
        _req: &'a InquiryRequest,
    ) -> BoxFuture<'a, Result<InquiryOutcome, ConnectorError>> {
        Box::pin(async move { Ok(InquiryOutcome::StillPending) })
    }
}

#[derive(Debug, Clone)]
enum IntentActionPlan {
    ManualVoid,
    ManualFullCaptureAndRefund {
        refund_pcts: Vec<u8>,
        over_refund_delta: i64,
    },
    ManualPartialCaptureAndRefund {
        cap1_pct: u8,
        cap2_remaining: bool,
        refund_pcts: Vec<u8>,
        over_refund_delta: i64,
    },
    AutoCaptureAndRefund {
        refund_pcts: Vec<u8>,
        over_refund_delta: i64,
    },
}

#[derive(Debug, Clone)]
struct IntentPlan {
    currency: Currency,
    amount_minor: i64,
    action: IntentActionPlan,
}

#[derive(Debug, Clone)]
struct ScenarioPlan {
    fee_bps: i32,
    fee_fixed_minor: i64,
    intents: Vec<IntentPlan>,
}

fn currency_strategy() -> impl Strategy<Value = Currency> {
    prop_oneof![
        Just(Currency::USD),
        Just(Currency::EUR),
        Just(Currency::GBP),
        Just(Currency::KWD),
        Just(Currency::JPY),
    ]
}

fn intent_plan_strategy() -> impl Strategy<Value = IntentPlan> {
    let pct_list = prop::collection::vec(1_u8..=100_u8, 0..=3);
    let action_strategy = prop_oneof![
        Just(IntentActionPlan::ManualVoid),
        (pct_list.clone(), 1_i64..=5_000_i64).prop_map(|(refund_pcts, over_refund_delta)| {
            IntentActionPlan::ManualFullCaptureAndRefund {
                refund_pcts,
                over_refund_delta,
            }
        }),
        (
            10_u8..=90_u8,
            any::<bool>(),
            pct_list.clone(),
            1_i64..=5_000_i64
        )
            .prop_map(
                |(cap1_pct, cap2_remaining, refund_pcts, over_refund_delta)| {
                    IntentActionPlan::ManualPartialCaptureAndRefund {
                        cap1_pct,
                        cap2_remaining,
                        refund_pcts,
                        over_refund_delta,
                    }
                }
            ),
        (pct_list, 1_i64..=5_000_i64).prop_map(|(refund_pcts, over_refund_delta)| {
            IntentActionPlan::AutoCaptureAndRefund {
                refund_pcts,
                over_refund_delta,
            }
        }),
    ];

    (
        currency_strategy(),
        5_000_i64..=500_000_i64,
        action_strategy,
    )
        .prop_map(|(currency, amount_minor, action)| IntentPlan {
            currency,
            amount_minor,
            action,
        })
}

fn scenario_strategy() -> impl Strategy<Value = ScenarioPlan> {
    (
        0_i32..=500_i32,
        0_i64..=50_i64,
        prop::collection::vec(intent_plan_strategy(), 1..=2),
    )
        .prop_map(|(fee_bps, fee_fixed_minor, intents)| ScenarioPlan {
            fee_bps,
            fee_fixed_minor,
            intents,
        })
}

fn sample_card_summary() -> Result<CardSummary, TestCaseError> {
    let token_id = VaultTokenId::parse(format!("tok_{}", Uuid::now_v7().simple()))
        .map_err(|e| TestCaseError::fail(e.to_string()))?;
    CardSummary::new(token_id, "424242", "4242", CardBrand::Visa, 12, 2030)
        .map_err(|e| TestCaseError::fail(e.to_string()))
}

async fn apply_refunds_and_assert_over_refund_rejected(
    service: &PaymentService,
    merchant_id: MerchantId,
    intent_id: domain::ids::PaymentIntentId,
    mut captured_minor: i64,
    refund_pcts: &[u8],
    over_refund_delta: i64,
) -> Result<(), TestCaseError> {
    let mut refunded_minor = 0_i64;

    for pct in refund_pcts {
        let remaining = captured_minor - refunded_minor;
        if remaining <= 0 {
            break;
        }
        let req_minor = ((remaining * i64::from(*pct)) / 100).max(1).min(remaining);
        let amount =
            PositiveMinorUnits::new(req_minor).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let res = service
            .create_refund(CreateRefundInput {
                merchant_id: Some(merchant_id),
                payment_intent_id: intent_id,
                amount: Some(amount),
                reason: Some("proptest refund".to_owned()),
                idempotency_key: Some(format!("ref-{}", Uuid::now_v7())),
            })
            .await
            .map_err(|e| TestCaseError::fail(format!("refund failed unexpectedly: {e}")))?;

        refunded_minor += req_minor;
        captured_minor = res.intent.captured_minor;
        prop_assert_eq!(res.intent.refunded_minor, refunded_minor);
    }

    let remaining = captured_minor - refunded_minor;
    let excessive_minor = remaining.saturating_add(over_refund_delta.max(1));
    let excessive_amt =
        PositiveMinorUnits::new(excessive_minor).map_err(|e| TestCaseError::fail(e.to_string()))?;

    let over_res = service
        .create_refund(CreateRefundInput {
            merchant_id: Some(merchant_id),
            payment_intent_id: intent_id,
            amount: Some(excessive_amt),
            reason: Some("intentional over-refund".to_owned()),
            idempotency_key: Some(format!("over-ref-{}", Uuid::now_v7())),
        })
        .await;

    prop_assert!(
        matches!(
            over_res,
            Err(PaymentServiceError::RefundExceedsCapturedAmount { .. })
        ),
        "expected RefundExceedsCapturedAmount for over-refund of {excessive_minor} (remaining {remaining}), got: {over_res:?}"
    );

    Ok(())
}

async fn verify_all_global_invariants(pool: &PgPool) -> Result<(), TestCaseError> {
    // 1. Global double-entry trial balance == 0 for every currency
    let trial_balances = ledger::verify_global_trial_balance(pool)
        .await
        .map_err(|e| TestCaseError::fail(format!("verify_global_trial_balance failed: {e}")))?;
    for tb in trial_balances {
        prop_assert!(
            tb.is_balanced,
            "trial balance not balanced for {}: debits={}, credits={}, variance={}",
            tb.currency,
            tb.total_debits_minor,
            tb.total_credits_minor,
            tb.variance_minor
        );
        prop_assert_eq!(tb.variance_minor, 0);
    }

    // 2. SUM(ledger_entries) matches ledger_balances.(pending_minor, posted_minor) for EVERY account
    let balance_mismatches = sqlx::query(
        r#"
        SELECT
            la.code,
            lb.pending_minor,
            lb.posted_minor,
            COALESCE(SUM(CASE WHEN lj.status = 'PENDING' THEN
                CASE
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'DEBIT' THEN le.amount_minor
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'CREDIT' THEN -le.amount_minor
                    WHEN la.account_type IN ('LIABILITY', 'EQUITY', 'REVENUE') AND le.direction = 'CREDIT' THEN le.amount_minor
                    ELSE -le.amount_minor
                END
            ELSE 0 END), 0)::BIGINT AS expected_pending_minor,
            COALESCE(SUM(CASE WHEN lj.status = 'POSTED' THEN
                CASE
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'DEBIT' THEN le.amount_minor
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'CREDIT' THEN -le.amount_minor
                    WHEN la.account_type IN ('LIABILITY', 'EQUITY', 'REVENUE') AND le.direction = 'CREDIT' THEN le.amount_minor
                    ELSE -le.amount_minor
                END
            ELSE 0 END), 0)::BIGINT AS expected_posted_minor
        FROM ledger_accounts la
        JOIN ledger_balances lb ON lb.account_id = la.id
        LEFT JOIN ledger_entries le ON le.account_id = la.id
        LEFT JOIN ledger_journals lj ON lj.id = le.journal_id
        GROUP BY la.id, la.code, lb.pending_minor, lb.posted_minor
        HAVING lb.pending_minor <> COALESCE(SUM(CASE WHEN lj.status = 'PENDING' THEN
                CASE
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'DEBIT' THEN le.amount_minor
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'CREDIT' THEN -le.amount_minor
                    WHEN la.account_type IN ('LIABILITY', 'EQUITY', 'REVENUE') AND le.direction = 'CREDIT' THEN le.amount_minor
                    ELSE -le.amount_minor
                END
            ELSE 0 END), 0)::BIGINT
           OR lb.posted_minor <> COALESCE(SUM(CASE WHEN lj.status = 'POSTED' THEN
                CASE
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'DEBIT' THEN le.amount_minor
                    WHEN la.account_type IN ('ASSET', 'EXPENSE') AND le.direction = 'CREDIT' THEN -le.amount_minor
                    WHEN la.account_type IN ('LIABILITY', 'EQUITY', 'REVENUE') AND le.direction = 'CREDIT' THEN le.amount_minor
                    ELSE -le.amount_minor
                END
            ELSE 0 END), 0)::BIGINT
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| TestCaseError::fail(format!("ledger balance reconciliation query failed: {e}")))?;

    if let Some(first) = balance_mismatches.first() {
        let code: String = first
            .try_get("code")
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let pending: i64 = first
            .try_get("pending_minor")
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let posted: i64 = first
            .try_get("posted_minor")
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let exp_pending: i64 = first
            .try_get("expected_pending_minor")
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let exp_posted: i64 = first
            .try_get("expected_posted_minor")
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        return Err(TestCaseError::fail(format!(
            "ledger_balances mismatch for account {code}: actual=({pending}, {posted}), expected=({exp_pending}, {exp_posted})"
        )));
    }

    // 3. No intent violates amount bounds
    let intent_violations = sqlx::query(
        r#"
        SELECT id, amount_minor, authorized_minor, captured_minor, refunded_minor
        FROM payment_intents
        WHERE refunded_minor > captured_minor
           OR captured_minor > authorized_minor
           OR authorized_minor > amount_minor
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| TestCaseError::fail(format!("intent invariant query failed: {e}")))?;

    prop_assert!(
        intent_violations.is_empty(),
        "found {} payment_intents violating amount bounds",
        intent_violations.len()
    );

    Ok(())
}

async fn execute_scenario(
    service: &PaymentService,
    pool: &PgPool,
    plan: ScenarioPlan,
) -> Result<(), TestCaseError> {
    let (merchant_id, _) = create_merchant_with_api_key(
        pool,
        "Proptest Merchant",
        Currency::USD,
        plan.fee_bps,
        plan.fee_fixed_minor,
    )
    .await
    .map_err(|e| TestCaseError::fail(format!("merchant creation failed: {e}")))?;

    for intent_plan in plan.intents {
        let capture_method = match intent_plan.action {
            IntentActionPlan::AutoCaptureAndRefund { .. } => CaptureMethod::Automatic,
            IntentActionPlan::ManualVoid
            | IntentActionPlan::ManualFullCaptureAndRefund { .. }
            | IntentActionPlan::ManualPartialCaptureAndRefund { .. } => CaptureMethod::Manual,
        };

        let amount = PositiveMinorUnits::new(intent_plan.amount_minor)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let created = service
            .create_intent(CreateIntentInput {
                merchant_id,
                amount,
                currency: intent_plan.currency,
                capture_method,
                customer_email: None,
                description: Some("proptest intent".to_owned()),
                metadata: serde_json::json!({}),
                expires_in_seconds: Some(3600),
            })
            .await
            .map_err(|e| TestCaseError::fail(format!("create_intent failed: {e}")))?;

        let card = sample_card_summary()?;
        let confirmed = service
            .confirm_intent(ConfirmIntentInput {
                merchant_id: Some(merchant_id),
                payment_intent_id: created.intent.id,
                card: Some(card),
                client_secret: None,
                three_ds_otp: None,
                idempotency_key: Some(format!("conf-{}", Uuid::now_v7())),
            })
            .await
            .map_err(|e| TestCaseError::fail(format!("confirm_intent failed: {e}")))?;

        match intent_plan.action {
            IntentActionPlan::ManualVoid => {
                prop_assert_eq!(confirmed.intent.status, PaymentIntentStatus::Authorized);
                let voided = service
                    .void_intent(VoidIntentInput {
                        merchant_id: Some(merchant_id),
                        payment_intent_id: created.intent.id,
                        idempotency_key: Some(format!("void-{}", Uuid::now_v7())),
                    })
                    .await
                    .map_err(|e| TestCaseError::fail(format!("void_intent failed: {e}")))?;
                prop_assert_eq!(voided.status, PaymentIntentStatus::Voided);
            }
            IntentActionPlan::ManualFullCaptureAndRefund {
                refund_pcts,
                over_refund_delta,
            } => {
                prop_assert_eq!(confirmed.intent.status, PaymentIntentStatus::Authorized);
                let captured = service
                    .capture_intent(CaptureIntentInput {
                        merchant_id: Some(merchant_id),
                        payment_intent_id: created.intent.id,
                        amount: None,
                        idempotency_key: Some(format!("cap-{}", Uuid::now_v7())),
                    })
                    .await
                    .map_err(|e| TestCaseError::fail(format!("full capture failed: {e}")))?;
                prop_assert_eq!(captured.status, PaymentIntentStatus::Captured);
                apply_refunds_and_assert_over_refund_rejected(
                    service,
                    merchant_id,
                    created.intent.id,
                    captured.captured_minor,
                    &refund_pcts,
                    over_refund_delta,
                )
                .await?;
            }
            IntentActionPlan::ManualPartialCaptureAndRefund {
                cap1_pct,
                cap2_remaining,
                refund_pcts,
                over_refund_delta,
            } => {
                prop_assert_eq!(confirmed.intent.status, PaymentIntentStatus::Authorized);
                let cap1_minor = ((intent_plan.amount_minor * i64::from(cap1_pct)) / 100)
                    .max(1)
                    .min(intent_plan.amount_minor - 1);
                let cap1_amt = PositiveMinorUnits::new(cap1_minor)
                    .map_err(|e| TestCaseError::fail(e.to_string()))?;

                let mut captured = service
                    .capture_intent(CaptureIntentInput {
                        merchant_id: Some(merchant_id),
                        payment_intent_id: created.intent.id,
                        amount: Some(cap1_amt),
                        idempotency_key: Some(format!("cap1-{}", Uuid::now_v7())),
                    })
                    .await
                    .map_err(|e| TestCaseError::fail(format!("partial capture 1 failed: {e}")))?;
                prop_assert_eq!(captured.status, PaymentIntentStatus::PartiallyCaptured);

                if cap2_remaining {
                    let rem_minor = intent_plan.amount_minor - cap1_minor;
                    let rem_amt = PositiveMinorUnits::new(rem_minor)
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    captured = service
                        .capture_intent(CaptureIntentInput {
                            merchant_id: Some(merchant_id),
                            payment_intent_id: created.intent.id,
                            amount: Some(rem_amt),
                            idempotency_key: Some(format!("cap2-{}", Uuid::now_v7())),
                        })
                        .await
                        .map_err(|e| {
                            TestCaseError::fail(format!("partial capture 2 failed: {e}"))
                        })?;
                    prop_assert_eq!(captured.status, PaymentIntentStatus::Captured);
                }

                apply_refunds_and_assert_over_refund_rejected(
                    service,
                    merchant_id,
                    created.intent.id,
                    captured.captured_minor,
                    &refund_pcts,
                    over_refund_delta,
                )
                .await?;
            }
            IntentActionPlan::AutoCaptureAndRefund {
                refund_pcts,
                over_refund_delta,
            } => {
                prop_assert_eq!(confirmed.intent.status, PaymentIntentStatus::Captured);
                apply_refunds_and_assert_over_refund_rejected(
                    service,
                    merchant_id,
                    created.intent.id,
                    confirmed.intent.captured_minor,
                    &refund_pcts,
                    over_refund_delta,
                )
                .await?;
            }
        }
    }

    verify_all_global_invariants(pool).await
}

#[test]
fn proptest_ledger_zero_sum_and_balance_invariants() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let ephemeral = rt.block_on(EphemeralPostgresDb::create_and_migrate())?;
    let pool = ephemeral.pool().clone();

    let mut registry = PopRegistry::new();
    registry.register(Arc::new(InstantPopConnector::new(PROVIDER_PRIMARY)));
    registry.register(Arc::new(InstantPopConnector::new(PROVIDER_BACKUP)));
    let circuit_breakers = Arc::new(CircuitBreakerRegistry::in_memory());
    let router = PoPRouter::new(pool.clone(), Arc::new(registry), circuit_breakers);
    let service = PaymentService::new(pool.clone(), router);

    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(500);

    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        ..ProptestConfig::default()
    });

    let run_result = runner.run(&scenario_strategy(), |scenario| {
        rt.block_on(execute_scenario(&service, &pool, scenario))
    });

    let drop_result = rt.block_on(ephemeral.drop_db());
    if let Err(err) = run_result {
        return Err(format!("ledger_zero_sum proptest failed: {err:?}").into());
    }
    drop_result?;

    Ok(())
}
