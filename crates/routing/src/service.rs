//! Two-phase payment orchestration service (`PaymentService`).
//!
//! Enforces the critical architectural invariant that **no PostgreSQL transaction is ever held open
//! across an outbound `ProcessorConnector` network `.await` call**.

use std::sync::Arc;

use rand::{TryRng, rngs::SysRng};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use subtle::ConstantTimeEq;
use time::{Duration, OffsetDateTime};

use connector_kit::{outcome_from_error, timed};
use domain::connector::{
    AuthRequest, CaptureRequest, ConnectorOutcome, ProcessorConnector, RefundRequest, VoidRequest,
};
use domain::ids::{
    LedgerAccountId, LedgerJournalId, MerchantId, PaymentAttemptId, PaymentIntentId, RefundId,
};
use domain::intent::{
    Authorizing, CaptureMethod, CaptureOutcome, CardSummary, HydratedIntent, NewPaymentIntent,
    PaymentIntent, PaymentIntentStatus, ReconProofSource, ReconResolvedIntent, ReconciliationProof,
    RefundOutcome,
};
use domain::money::{
    BasisPoints, Currency, NonNegativeMinorUnits, PositiveMinorUnits, PositiveMoney, calculate_fee,
};
use domain::secrets::Redacted;
use ledger::{
    CaptureAmounts, JournalContext, JournalDraft, MerchantLedgerAccounts, SystemLedgerAccounts,
    build_auth_hold_journal, build_auth_release_journal, build_auth_void_journal,
    build_capture_journal, build_refund_journal, ensure_merchant_accounts, post_journal,
    post_journals, resolve_system_accounts, select_bucket,
};
use storage::audit::{AuditEntry, append_audit_log};
use storage::merchants::{MerchantRow, MerchantStatus, get_merchant};
use storage::outbox::enqueue_event;
use storage::payments::{
    NewPaymentAttempt, NewRefund, PaymentAttemptRow, PaymentAttemptStatus, PaymentIntentRow,
    RefundRow, RefundStatus, UpdatePaymentAttempt, insert_attempt, insert_intent, insert_refund,
    list_attempts_for_intent, load_intent_by_id, load_intent_for_merchant, update_attempt,
    update_intent_optimistic, update_refund_status,
};
use storage::pops::{PopConfigRow, list_all_pops};

use crate::circuit_breaker::CircuitBreakerRegistry;
use crate::error::PaymentServiceError;
use crate::router::{PoPRouter, SelectedPop};

const DEFAULT_INTENT_EXPIRY_SECONDS: i64 = 3_600;

/// Input parameters for [`PaymentService::create_intent`].
#[derive(Debug, Clone)]
pub struct CreateIntentInput {
    /// Owning merchant tenant ID.
    pub merchant_id: MerchantId,
    /// Strictly positive payment amount in minor units.
    pub amount: PositiveMinorUnits,
    /// ISO 4217 currency.
    pub currency: Currency,
    /// Automatic or manual capture mode.
    pub capture_method: CaptureMethod,
    /// Optional customer email address.
    pub customer_email: Option<String>,
    /// Optional human-readable description.
    pub description: Option<String>,
    /// Arbitrary merchant metadata JSON.
    pub metadata: serde_json::Value,
    /// Optional intent lifetime in seconds (defaults to `3600` seconds).
    pub expires_in_seconds: Option<i64>,
}

/// Result returned by [`PaymentService::create_intent`] containing the persisted intent and one-time `client_secret`.
#[derive(Debug, Clone)]
pub struct CreatedIntentResult {
    /// Newly created `CREATED` payment intent row.
    pub intent: PaymentIntentRow,
    /// Raw hosted-checkout `client_secret` (`cs_test_...`), redacted in `Debug`/`Display`.
    pub client_secret: Redacted<String>,
}

impl CreatedIntentResult {
    /// Exposes the generated `client_secret` for API serialization back to the merchant.
    #[must_use]
    pub fn client_secret(&self) -> &str {
        self.client_secret.expose()
    }
}

/// Input parameters for [`PaymentService::confirm_intent`].
#[derive(Debug, Clone)]
pub struct ConfirmIntentInput {
    /// Optional merchant scope (enforces tenant isolation when `Some`; omitted for `client_secret` checkout).
    pub merchant_id: Option<MerchantId>,
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Non-sensitive tokenized card metadata (required when confirming from `CREATED`).
    pub card: Option<CardSummary>,
    /// Optional hosted-checkout `client_secret` verified in constant time when provided.
    pub client_secret: Option<Redacted<String>>,
    /// Optional 3DS2 OTP challenge response when resuming `REQUIRES_ACTION`.
    pub three_ds_otp: Option<String>,
    /// Optional caller idempotency key.
    pub idempotency_key: Option<String>,
}

/// Input parameters for [`PaymentService::complete_3ds`].
#[derive(Debug, Clone)]
pub struct Complete3dsInput {
    /// Optional merchant scope.
    pub merchant_id: Option<MerchantId>,
    /// Target payment intent ID in `REQUIRES_ACTION` state.
    pub payment_intent_id: PaymentIntentId,
    /// Optional hosted-checkout `client_secret`.
    pub client_secret: Option<Redacted<String>>,
    /// 3DS2 challenge OTP / authentication response.
    pub three_ds_otp: String,
    /// Optional caller idempotency key.
    pub idempotency_key: Option<String>,
}

/// Result returned by [`PaymentService::confirm_intent`] and [`PaymentService::complete_3ds`].
#[derive(Debug, Clone)]
pub struct ConfirmIntentResult {
    /// Final persisted payment intent state.
    pub intent: PaymentIntentRow,
    /// All payment attempts recorded for this intent in ascending order.
    pub attempts: Vec<PaymentAttemptRow>,
}

/// Input parameters for [`PaymentService::capture_intent`].
#[derive(Debug, Clone)]
pub struct CaptureIntentInput {
    /// Optional merchant scope.
    pub merchant_id: Option<MerchantId>,
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Optional capture amount (defaults to remaining capturable amount).
    pub amount: Option<PositiveMinorUnits>,
    /// Optional caller idempotency key.
    pub idempotency_key: Option<String>,
}

/// Input parameters for [`PaymentService::void_intent`].
#[derive(Debug, Clone)]
pub struct VoidIntentInput {
    /// Optional merchant scope.
    pub merchant_id: Option<MerchantId>,
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Optional caller idempotency key.
    pub idempotency_key: Option<String>,
}

/// Input parameters for [`PaymentService::create_refund`].
#[derive(Debug, Clone)]
pub struct CreateRefundInput {
    /// Optional merchant scope.
    pub merchant_id: Option<MerchantId>,
    /// Target payment intent ID.
    pub payment_intent_id: PaymentIntentId,
    /// Optional refund amount (defaults to remaining refundable amount).
    pub amount: Option<PositiveMinorUnits>,
    /// Optional human-readable refund reason.
    pub reason: Option<String>,
    /// Optional caller idempotency key.
    pub idempotency_key: Option<String>,
}

/// Result returned by [`PaymentService::create_refund`].
#[derive(Debug, Clone)]
pub struct RefundResult {
    /// Persisted refund row.
    pub refund: RefundRow,
    /// Updated parent payment intent row.
    pub intent: PaymentIntentRow,
}

/// Top-level payment orchestration service coordinating storage, ledger, PoP routing, and outbox.
#[derive(Debug, Clone)]
pub struct PaymentService {
    pool: PgPool,
    router: PoPRouter,
}

impl PaymentService {
    /// Creates a new [`PaymentService`].
    #[must_use]
    pub const fn new(pool: PgPool, router: PoPRouter) -> Self {
        Self { pool, router }
    }

    /// Borrows the underlying [`PgPool`].
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Borrows the underlying [`PoPRouter`].
    #[must_use]
    pub const fn router(&self) -> &PoPRouter {
        &self.router
    }

    /// Creates a new [`PaymentIntent`] in `CREATED` status with a hashed random `client_secret`.
    pub async fn create_intent(
        &self,
        input: CreateIntentInput,
    ) -> Result<CreatedIntentResult, PaymentServiceError> {
        let merchant = load_active_merchant(&self.pool, input.merchant_id).await?;
        let client_secret = generate_client_secret()?;
        let client_secret_hash = sha256_bytes(client_secret.as_bytes());

        let now = OffsetDateTime::now_utc();
        let ttl_secs = input
            .expires_in_seconds
            .unwrap_or(DEFAULT_INTENT_EXPIRY_SECONDS)
            .max(60);
        let expires_at = now + Duration::seconds(ttl_secs);

        let intent_id = PaymentIntentId::new();
        let domain_intent = PaymentIntent::new(NewPaymentIntent {
            id: intent_id,
            merchant_id: merchant.id,
            amount: input.amount,
            currency: input.currency,
            capture_method: input.capture_method,
            customer_email: input.customer_email,
            description: input.description,
            metadata: input.metadata,
            expires_at,
            created_at: now,
        });

        let mut tx = self.pool.begin().await?;
        insert_intent(&mut tx, &domain_intent, &client_secret_hash).await?;
        let row = load_intent_for_merchant(&mut *tx, intent_id, merchant.id)
            .await?
            .ok_or(PaymentServiceError::IntentNotFound(intent_id))?;
        tx.commit().await?;

        Ok(CreatedIntentResult {
            intent: row,
            client_secret: Redacted::new(client_secret),
        })
    }

    /// Confirms a `CREATED` (or `REQUIRES_ACTION`) payment intent using strict 2-phase DB/network separation.
    pub async fn confirm_intent(
        &self,
        input: ConfirmIntentInput,
    ) -> Result<ConfirmIntentResult, PaymentServiceError> {
        // Pre-flight reads on pool before opening Tx 1.
        let initial_row =
            load_intent_scoped(&self.pool, input.payment_intent_id, input.merchant_id).await?;
        verify_client_secret_if_present(&initial_row, input.client_secret.as_ref())?;
        let merchant = load_active_merchant(&self.pool, initial_row.merchant_id).await?;

        if OffsetDateTime::now_utc() >= initial_row.expires_at {
            return Err(PaymentServiceError::IntentExpired {
                intent_id: initial_row.id,
                expires_at: initial_row.expires_at,
            });
        }

        let mut candidates = self
            .router
            .select_pops_for_currency(initial_row.currency)
            .await?;
        if candidates.is_empty() {
            return Err(PaymentServiceError::NoHealthyPopAvailable {
                currency: initial_row.currency,
            });
        }

        if initial_row.status == PaymentIntentStatus::RequiresAction {
            let prior_attempts = list_attempts_for_intent(&self.pool, initial_row.id).await?;
            if let Some(prev_provider) = prior_attempts
                .iter()
                .rev()
                .find(|a| a.status == PaymentAttemptStatus::Requires3ds)
                .map(|a| a.provider_id.as_str())
                && let Some(pos) = candidates
                    .iter()
                    .position(|c| c.config.provider_id == prev_provider)
                && pos > 0
            {
                let preferred = candidates.remove(pos);
                candidates.insert(0, preferred);
            }
        }

        // Acquire a circuit-breaker permit for the primary PoP before opening Tx 1.
        let (primary_pop, fallback_pops) = self
            .select_permitted_primary(candidates, initial_row.currency)
            .await?;

        // -----------------------------------------------------------------
        // Tx 1: Validate typestate, transition -> Authorizing, insert Attempt #1, COMMIT.
        // -----------------------------------------------------------------
        let (authorizing, card_summary, attempt_1) = {
            let mut tx1 = self.pool.begin().await?;
            let row =
                load_intent_scoped(&mut *tx1, input.payment_intent_id, input.merchant_id).await?;
            verify_client_secret_if_present(&row, input.client_secret.as_ref())?;
            let now = OffsetDateTime::now_utc();
            if now >= row.expires_at {
                return Err(PaymentServiceError::IntentExpired {
                    intent_id: row.id,
                    expires_at: row.expires_at,
                });
            }

            let hydrated = row.to_hydrated()?;
            let (authorizing, card_summary, attempt_number) = match hydrated {
                HydratedIntent::Created(created) => {
                    let card = input
                        .card
                        .clone()
                        .ok_or(PaymentServiceError::MissingCardSummary)?;
                    (created.start_authorization(card.clone(), now), card, 1_i32)
                }
                HydratedIntent::RequiresAction(req_action) => {
                    let card = input
                        .card
                        .clone()
                        .or_else(|| req_action.card().cloned())
                        .ok_or(PaymentServiceError::MissingCardSummary)?;
                    let prior = list_attempts_for_intent(&mut *tx1, row.id).await?;
                    let next_num = prior
                        .last()
                        .map_or(1, |a| a.attempt_number.saturating_add(1));
                    (req_action.resume_authorization(now), card, next_num)
                }
                other => {
                    return Err(PaymentServiceError::InvalidIntentState {
                        intent_id: row.id,
                        current_status: other.status(),
                        expected: "CREATED or REQUIRES_ACTION",
                    });
                }
            };

            update_intent_optimistic(
                &mut tx1,
                &authorizing.to_snapshot(),
                PaymentIntentStatus::Authorizing,
                None,
            )
            .await?;

            let attempt = insert_attempt(
                &mut *tx1,
                &NewPaymentAttempt {
                    id: None,
                    payment_intent_id: authorizing.id(),
                    attempt_number,
                    provider_id: primary_pop.config.provider_id.clone(),
                },
            )
            .await?;

            tx1.commit().await?;
            (authorizing, card_summary, attempt)
        };
        // Tx 1 is dropped and closed here — ZERO open DB transactions during PoP HTTP I/O.

        // -----------------------------------------------------------------
        // Network I/O 1: Call primary PoP connector.
        // -----------------------------------------------------------------
        let auth_req_1 = AuthRequest {
            payment_intent_id: authorizing.id(),
            attempt_id: attempt_1.id,
            merchant_id: authorizing.merchant_id(),
            amount: authorizing.money(),
            capture_method: authorizing.capture_method(),
            card: card_summary.clone(),
            idempotency_key: attempt_1.id.to_string(),
            customer_email: authorizing.customer_email().map(str::to_owned),
            three_ds_otp: input.three_ds_otp.clone(),
        };

        let outcome_1 = dispatch_authorize(
            &primary_pop.connector,
            &auth_req_1,
            self.router.circuit_breakers(),
        )
        .await?;

        // -----------------------------------------------------------------
        // Optional Cascading Soft-Decline Failover to secondary PoP.
        // -----------------------------------------------------------------
        let (final_pop, final_attempt, final_outcome) = match &outcome_1 {
            ConnectorOutcome::SoftDeclined {
                retryable_on_other_pop: true,
                code,
                raw_code,
                latency_ms,
                ..
            } if merchant.auto_failover_enabled => {
                if let Some(secondary_pop) = self.select_permitted_fallback(fallback_pops).await {
                    // Short Tx: mark Attempt #1 SOFT_DECLINED, insert Attempt #2 PENDING, COMMIT.
                    let attempt_2 = {
                        let mut tx_failover = self.pool.begin().await?;
                        update_attempt(
                            &mut *tx_failover,
                            &UpdatePaymentAttempt {
                                id: attempt_1.id,
                                status: PaymentAttemptStatus::SoftDeclined,
                                pop_reference: None,
                                auth_code: None,
                                canonical_decline_code: Some(*code),
                                raw_provider_code: Some(raw_code.clone()),
                                latency_ms: Some(clamp_latency(*latency_ms)),
                            },
                        )
                        .await?;

                        let next = insert_attempt(
                            &mut *tx_failover,
                            &NewPaymentAttempt {
                                id: None,
                                payment_intent_id: authorizing.id(),
                                attempt_number: attempt_1.attempt_number.saturating_add(1),
                                provider_id: secondary_pop.config.provider_id.clone(),
                            },
                        )
                        .await?;
                        tx_failover.commit().await?;
                        next
                    };

                    // Network I/O 2: Call secondary PoP connector (NO DB Tx open!).
                    let auth_req_2 = AuthRequest {
                        payment_intent_id: authorizing.id(),
                        attempt_id: attempt_2.id,
                        merchant_id: authorizing.merchant_id(),
                        amount: authorizing.money(),
                        capture_method: authorizing.capture_method(),
                        card: card_summary,
                        idempotency_key: attempt_2.id.to_string(),
                        customer_email: authorizing.customer_email().map(str::to_owned),
                        three_ds_otp: input.three_ds_otp,
                    };
                    let outcome_2 = dispatch_authorize(
                        &secondary_pop.connector,
                        &auth_req_2,
                        self.router.circuit_breakers(),
                    )
                    .await?;
                    (secondary_pop, attempt_2, outcome_2)
                } else {
                    (primary_pop, attempt_1, outcome_1)
                }
            }
            _ => (primary_pop, attempt_1, outcome_1),
        };

        // -----------------------------------------------------------------
        // Tx 2: Atomic final commit (Attempt + Intent + Ledger + Outbox).
        // -----------------------------------------------------------------
        let mut tx2 = self.pool.begin().await?;
        let now = OffsetDateTime::now_utc();
        let merch_accounts =
            ensure_merchant_accounts(&mut tx2, merchant.id, authorizing.currency()).await?;

        self.finalize_authorization_tx(
            &mut tx2,
            FinalizeAuthParams {
                authorizing,
                merchant: &merchant,
                pop_cfg: &final_pop.config,
                attempt_id: final_attempt.id,
                outcome: final_outcome,
                merch_accounts,
                now,
            },
        )
        .await?;

        let final_intent =
            load_intent_scoped(&mut *tx2, input.payment_intent_id, input.merchant_id).await?;
        let attempts = list_attempts_for_intent(&mut *tx2, input.payment_intent_id).await?;
        tx2.commit().await?;

        Ok(ConfirmIntentResult {
            intent: final_intent,
            attempts,
        })
    }

    /// Completes a 3DS2 challenge on a `REQUIRES_ACTION` payment intent.
    pub async fn complete_3ds(
        &self,
        input: Complete3dsInput,
    ) -> Result<ConfirmIntentResult, PaymentServiceError> {
        self.confirm_intent(ConfirmIntentInput {
            merchant_id: input.merchant_id,
            payment_intent_id: input.payment_intent_id,
            card: None,
            client_secret: input.client_secret,
            three_ds_otp: Some(input.three_ds_otp),
            idempotency_key: input.idempotency_key,
        })
        .await
    }

    /// Captures full or partial funds from an `AUTHORIZED` (or `PARTIALLY_CAPTURED`) payment intent.
    pub async fn capture_intent(
        &self,
        input: CaptureIntentInput,
    ) -> Result<PaymentIntentRow, PaymentServiceError> {
        let initial_row =
            load_intent_scoped(&self.pool, input.payment_intent_id, input.merchant_id).await?;
        let merchant = load_active_merchant(&self.pool, initial_row.merchant_id).await?;

        let (capture_amount, currency, pop_reference, provider_id, pop_cost_cfg) = {
            let hydrated = initial_row.to_hydrated()?;
            let remaining = match &hydrated {
                HydratedIntent::Authorized(intent) => intent.remaining_capturable(),
                HydratedIntent::PartiallyCaptured(intent) => intent.remaining_capturable(),
                other => {
                    return Err(PaymentServiceError::InvalidIntentState {
                        intent_id: initial_row.id,
                        current_status: other.status(),
                        expected: "AUTHORIZED or PARTIALLY_CAPTURED",
                    });
                }
            };

            let capture_amount = match input.amount {
                Some(amt) => {
                    if amt.as_non_negative() > remaining {
                        let authorized = PositiveMinorUnits::new(initial_row.amount_minor)?;
                        return Err(PaymentServiceError::CaptureExceedsAuthorized {
                            requested: amt,
                            remaining_capturable: remaining,
                            authorized,
                        });
                    }
                    amt
                }
                None => remaining.into_positive().map_err(|_| {
                    PaymentServiceError::InvalidIntentState {
                        intent_id: initial_row.id,
                        current_status: initial_row.status,
                        expected: "AUTHORIZED with remaining capturable > 0",
                    }
                })?,
            };

            let attempts = list_attempts_for_intent(&self.pool, initial_row.id).await?;
            let winning = find_winning_attempt(&attempts, initial_row.id)?;
            let pop_ref = winning
                .pop_reference
                .clone()
                .ok_or(PaymentServiceError::MissingPopReference(initial_row.id))?;
            let pop_cfg = find_pop_config(&self.pool, &winning.provider_id).await?;
            (
                capture_amount,
                initial_row.currency,
                pop_ref,
                winning.provider_id.clone(),
                pop_cfg,
            )
        };

        let connector = self.router.connector_for(&provider_id)?;
        let capture_attempt_id = PaymentAttemptId::new();
        let req = CaptureRequest {
            payment_intent_id: initial_row.id,
            attempt_id: capture_attempt_id,
            pop_reference,
            amount: PositiveMoney::new(capture_amount, currency),
            idempotency_key: input
                .idempotency_key
                .unwrap_or_else(|| capture_attempt_id.to_string()),
        };

        // Network I/O (NO DB Tx open!).
        let outcome = dispatch_capture(&connector, &req, self.router.circuit_breakers()).await?;

        // Tx 2: Atomic state + ledger + outbox commit.
        let mut tx2 = self.pool.begin().await?;
        let current_row =
            load_intent_scoped(&mut *tx2, input.payment_intent_id, input.merchant_id).await?;
        let hydrated = current_row.to_hydrated()?;
        let now = OffsetDateTime::now_utc();

        match outcome {
            ConnectorOutcome::Captured { .. } => {
                let cap_outcome = match hydrated {
                    HydratedIntent::Authorized(intent) => intent.capture(capture_amount, now)?,
                    HydratedIntent::PartiallyCaptured(intent) => {
                        intent.capture(capture_amount, now)?
                    }
                    other => {
                        return Err(PaymentServiceError::InvalidIntentState {
                            intent_id: current_row.id,
                            current_status: other.status(),
                            expected: "AUTHORIZED or PARTIALLY_CAPTURED",
                        });
                    }
                };

                let (snapshot, new_status) = match &cap_outcome {
                    CaptureOutcome::Full(i) => (i.to_snapshot(), PaymentIntentStatus::Captured),
                    CaptureOutcome::Partial(i) => {
                        (i.to_snapshot(), PaymentIntentStatus::PartiallyCaptured)
                    }
                };
                update_intent_optimistic(&mut tx2, &snapshot, new_status, None).await?;

                let merch_accounts =
                    ensure_merchant_accounts(&mut tx2, merchant.id, currency).await?;
                let mut drafts: Vec<JournalDraft> = Vec::with_capacity(2);
                if let Some((auth_hold_id, auth_acq_receivable)) =
                    find_auth_hold_journal(&mut tx2, current_row.id).await?
                {
                    let release_journal_id = LedgerJournalId::new();
                    drafts.push(build_auth_release_journal(
                        JournalContext {
                            journal_id: release_journal_id,
                            idempotency_key: format!(
                                "auth_release:{}:{capture_attempt_id}",
                                current_row.id
                            ),
                            payment_intent_id: current_row.id,
                            currency,
                            description: format!(
                                "Release auth hold for capture of {}",
                                current_row.id
                            ),
                        },
                        auth_hold_id,
                        capture_amount,
                        merch_accounts,
                        auth_acq_receivable,
                    ));
                }

                let cap_draft = build_capture_settlement_draft(
                    &mut tx2,
                    CaptureJournalParams {
                        intent_id: current_row.id,
                        idempotency_key: &format!(
                            "capture:{}:{capture_attempt_id}",
                            current_row.id
                        ),
                        gross: capture_amount,
                        currency,
                        merchant: &merchant,
                        provider_id: &provider_id,
                        pop_cost_cfg: pop_cost_cfg.as_ref(),
                        merch_accounts,
                        sys_accounts: None,
                    },
                )
                .await?;
                drafts.push(cap_draft);
                post_journals(&mut tx2, drafts).await?;

                enqueue_event(
                    &mut tx2,
                    merchant.id,
                    "payment_intent.succeeded",
                    current_row.id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": current_row.id,
                        "merchant_id": merchant.id,
                        "status": new_status.as_str(),
                        "captured_amount_minor": snapshot.captured_amount.get(),
                        "capture_delta_minor": capture_amount.get(),
                        "currency": currency.as_str(),
                    }),
                )
                .await?;
            }
            ConnectorOutcome::TimeoutAmbiguous { reason, .. } => match hydrated {
                HydratedIntent::Authorized(intent) => {
                    let unknown = intent.mark_unknown_pending_recon(now);
                    update_intent_optimistic(
                        &mut tx2,
                        &unknown.to_snapshot(),
                        PaymentIntentStatus::UnknownPendingRecon,
                        None,
                    )
                    .await?;
                    enqueue_event(
                        &mut tx2,
                        merchant.id,
                        "payment_intent.pending_reconciliation",
                        current_row.id.into_uuid(),
                        serde_json::json!({
                            "payment_intent_id": current_row.id,
                            "merchant_id": merchant.id,
                            "status": PaymentIntentStatus::UnknownPendingRecon.as_str(),
                            "reason": reason,
                        }),
                    )
                    .await?;
                    let updated =
                        load_intent_scoped(&mut *tx2, current_row.id, input.merchant_id).await?;
                    tx2.commit().await?;
                    return Ok(updated);
                }
                _ => {
                    return Err(PaymentServiceError::TimeoutAmbiguous { reason });
                }
            },
            ConnectorOutcome::HardDeclined { code, message, .. }
            | ConnectorOutcome::SoftDeclined { code, message, .. } => {
                return Err(PaymentServiceError::UpstreamDeclined { code, message });
            }
            other => {
                return Err(PaymentServiceError::TimeoutAmbiguous {
                    reason: format!("unexpected capture outcome: {other:?}"),
                });
            }
        }

        let updated = load_intent_scoped(&mut *tx2, current_row.id, input.merchant_id).await?;
        tx2.commit().await?;
        Ok(updated)
    }

    /// Voids an `AUTHORIZED` (or unconfirmed `CREATED`) payment intent.
    pub async fn void_intent(
        &self,
        input: VoidIntentInput,
    ) -> Result<PaymentIntentRow, PaymentServiceError> {
        let initial_row =
            load_intent_scoped(&self.pool, input.payment_intent_id, input.merchant_id).await?;
        let hydrated = initial_row.to_hydrated()?;

        if let HydratedIntent::Created(created) = hydrated {
            let mut tx = self.pool.begin().await?;
            let now = OffsetDateTime::now_utc();
            let voided = created.cancel_before_auth(now);
            update_intent_optimistic(
                &mut tx,
                &voided.to_snapshot(),
                PaymentIntentStatus::Voided,
                None,
            )
            .await?;
            enqueue_event(
                &mut tx,
                initial_row.merchant_id,
                "payment_intent.voided",
                initial_row.id.into_uuid(),
                serde_json::json!({
                    "payment_intent_id": initial_row.id,
                    "merchant_id": initial_row.merchant_id,
                    "status": PaymentIntentStatus::Voided.as_str(),
                }),
            )
            .await?;
            let updated = load_intent_scoped(&mut *tx, initial_row.id, input.merchant_id).await?;
            tx.commit().await?;
            return Ok(updated);
        }

        if !matches!(hydrated, HydratedIntent::Authorized(_)) {
            return Err(PaymentServiceError::InvalidIntentState {
                intent_id: initial_row.id,
                current_status: hydrated.status(),
                expected: "CREATED or AUTHORIZED",
            });
        }

        let attempts = list_attempts_for_intent(&self.pool, initial_row.id).await?;
        let winning = find_winning_attempt(&attempts, initial_row.id)?;
        let pop_reference = winning
            .pop_reference
            .clone()
            .ok_or(PaymentServiceError::MissingPopReference(initial_row.id))?;
        let connector = self.router.connector_for(&winning.provider_id)?;
        let void_attempt_id = PaymentAttemptId::new();
        let req = VoidRequest {
            payment_intent_id: initial_row.id,
            attempt_id: void_attempt_id,
            pop_reference,
            idempotency_key: input
                .idempotency_key
                .unwrap_or_else(|| void_attempt_id.to_string()),
        };

        // Network I/O (NO DB Tx open!).
        let outcome = dispatch_void(&connector, &req, self.router.circuit_breakers()).await?;

        // Tx 2: Atomic state + AUTH_VOID journal + outbox commit.
        let mut tx2 = self.pool.begin().await?;
        let current_row =
            load_intent_scoped(&mut *tx2, input.payment_intent_id, input.merchant_id).await?;
        let HydratedIntent::Authorized(authorized) = current_row.to_hydrated()? else {
            return Err(PaymentServiceError::InvalidIntentState {
                intent_id: current_row.id,
                current_status: current_row.status,
                expected: "AUTHORIZED",
            });
        };
        let now = OffsetDateTime::now_utc();

        match outcome {
            ConnectorOutcome::Voided { .. } => {
                let amount = authorized.amount();
                let currency = authorized.currency();
                let voided = authorized.void(now);
                update_intent_optimistic(
                    &mut tx2,
                    &voided.to_snapshot(),
                    PaymentIntentStatus::Voided,
                    None,
                )
                .await?;

                let merch_accounts =
                    ensure_merchant_accounts(&mut tx2, current_row.merchant_id, currency).await?;
                if let Some((auth_hold_id, auth_acq_receivable)) =
                    find_auth_hold_journal(&mut tx2, current_row.id).await?
                {
                    let void_journal_id = LedgerJournalId::new();
                    let draft = build_auth_void_journal(
                        JournalContext {
                            journal_id: void_journal_id,
                            idempotency_key: format!(
                                "auth_void:{}:{void_attempt_id}",
                                current_row.id
                            ),
                            payment_intent_id: current_row.id,
                            currency,
                            description: format!("Void authorization hold for {}", current_row.id),
                        },
                        auth_hold_id,
                        amount,
                        merch_accounts,
                        auth_acq_receivable,
                    );
                    post_journal(&mut tx2, draft).await?;
                }

                enqueue_event(
                    &mut tx2,
                    current_row.merchant_id,
                    "payment_intent.voided",
                    current_row.id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": current_row.id,
                        "merchant_id": current_row.merchant_id,
                        "status": PaymentIntentStatus::Voided.as_str(),
                    }),
                )
                .await?;
            }
            ConnectorOutcome::TimeoutAmbiguous { reason, .. } => {
                let unknown = authorized.mark_unknown_pending_recon(now);
                update_intent_optimistic(
                    &mut tx2,
                    &unknown.to_snapshot(),
                    PaymentIntentStatus::UnknownPendingRecon,
                    None,
                )
                .await?;
                enqueue_event(
                    &mut tx2,
                    current_row.merchant_id,
                    "payment_intent.pending_reconciliation",
                    current_row.id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": current_row.id,
                        "merchant_id": current_row.merchant_id,
                        "status": PaymentIntentStatus::UnknownPendingRecon.as_str(),
                        "reason": reason,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::HardDeclined { code, message, .. }
            | ConnectorOutcome::SoftDeclined { code, message, .. } => {
                return Err(PaymentServiceError::UpstreamDeclined { code, message });
            }
            other => {
                return Err(PaymentServiceError::TimeoutAmbiguous {
                    reason: format!("unexpected void outcome: {other:?}"),
                });
            }
        }

        let updated = load_intent_scoped(&mut *tx2, current_row.id, input.merchant_id).await?;
        tx2.commit().await?;
        Ok(updated)
    }

    /// Creates a full or partial refund against a `CAPTURED`, `PARTIALLY_CAPTURED`, or `PARTIALLY_REFUNDED` intent.
    pub async fn create_refund(
        &self,
        input: CreateRefundInput,
    ) -> Result<RefundResult, PaymentServiceError> {
        // Tx 1: Lock parent intent row, verify refundable balance (including pending refunds),
        // insert refund row as PENDING, COMMIT.
        let (refund_row, refund_amount, currency, pop_reference, provider_id) = {
            let mut tx1 = self.pool.begin().await?;
            sqlx::query!(
                r#"
                SELECT id
                FROM payment_intents
                WHERE id = $1
                FOR UPDATE
                "#,
                input.payment_intent_id.into_uuid()
            )
            .fetch_optional(&mut *tx1)
            .await?;

            let row =
                load_intent_scoped(&mut *tx1, input.payment_intent_id, input.merchant_id).await?;
            let hydrated = row.to_hydrated()?;
            let (captured_amt, already_refunded, remaining_refundable) = match &hydrated {
                HydratedIntent::Captured(i) => (
                    i.captured_amount(),
                    i.refunded_amount(),
                    i.remaining_refundable(),
                ),
                HydratedIntent::PartiallyCaptured(i) => (
                    i.captured_amount(),
                    i.refunded_amount(),
                    i.remaining_refundable(),
                ),
                HydratedIntent::PartiallyRefunded(i) => (
                    i.captured_amount(),
                    i.refunded_amount(),
                    i.remaining_refundable(),
                ),
                HydratedIntent::Refunded(i) => {
                    let requested = match input.amount {
                        Some(amt) => amt,
                        None => PositiveMinorUnits::new(1)?,
                    };
                    return Err(PaymentServiceError::RefundExceedsCapturedAmount {
                        requested,
                        already_refunded: i.refunded_amount(),
                        captured: i.captured_amount(),
                    });
                }
                other => {
                    return Err(PaymentServiceError::InvalidIntentState {
                        intent_id: row.id,
                        current_status: other.status(),
                        expected: "CAPTURED, PARTIALLY_CAPTURED, or PARTIALLY_REFUNDED",
                    });
                }
            };

            let inflight_or_done = sum_pending_and_succeeded_refunds(&mut tx1, row.id).await?;
            let refund_amount = match input.amount {
                Some(amt) => amt,
                None => match remaining_refundable.into_positive() {
                    Ok(pos) => pos,
                    Err(_) => {
                        return Err(PaymentServiceError::RefundExceedsCapturedAmount {
                            requested: PositiveMinorUnits::new(1)?,
                            already_refunded,
                            captured: captured_amt,
                        });
                    }
                },
            };

            let effective_refunded = if inflight_or_done > already_refunded {
                inflight_or_done
            } else {
                already_refunded
            };
            let new_total = effective_refunded
                .checked_add(refund_amount.as_non_negative())
                .map_err(|_| {
                    PaymentServiceError::Domain(domain::intent::IntentError::AmountOverflow)
                })?;
            if new_total > captured_amt {
                return Err(PaymentServiceError::RefundExceedsCapturedAmount {
                    requested: refund_amount,
                    already_refunded: effective_refunded,
                    captured: captured_amt,
                });
            }

            let attempts = list_attempts_for_intent(&mut *tx1, row.id).await?;
            let winning = find_winning_attempt(&attempts, row.id)?;
            let pop_ref = winning
                .pop_reference
                .clone()
                .ok_or(PaymentServiceError::MissingPopReference(row.id))?;

            let inserted = insert_refund(
                &mut *tx1,
                &NewRefund {
                    id: None,
                    payment_intent_id: row.id,
                    merchant_id: row.merchant_id,
                    amount: refund_amount,
                    currency: row.currency,
                    status: RefundStatus::Pending,
                    reason: input.reason.clone(),
                    pop_reference: None,
                },
            )
            .await?;

            tx1.commit().await?;
            (
                inserted,
                refund_amount,
                row.currency,
                pop_ref,
                winning.provider_id.clone(),
            )
        };
        // Tx 1 dropped — ZERO DB transactions open during PoP refund HTTP call.

        let connector = self.router.connector_for(&provider_id)?;
        let req = RefundRequest {
            payment_intent_id: refund_row.payment_intent_id,
            refund_id: refund_row.id,
            pop_reference,
            amount: PositiveMoney::new(refund_amount, currency),
            reason: input.reason,
            idempotency_key: input
                .idempotency_key
                .unwrap_or_else(|| refund_row.id.to_string()),
        };

        // Network I/O (NO DB Tx open!).
        let outcome = dispatch_refund(&connector, &req, self.router.circuit_breakers()).await?;

        // Tx 2: Atomic refund update + intent transition + REFUND journal + outbox commit.
        let mut tx2 = self.pool.begin().await?;
        let current_row =
            load_intent_scoped(&mut *tx2, refund_row.payment_intent_id, input.merchant_id).await?;
        let now = OffsetDateTime::now_utc();

        match outcome {
            ConnectorOutcome::Refunded { pop_reference, .. } => {
                update_refund_status(
                    &mut *tx2,
                    refund_row.id,
                    RefundStatus::Succeeded,
                    Some(&pop_reference),
                )
                .await?;

                let ref_outcome = match current_row.to_hydrated()? {
                    HydratedIntent::Captured(i) => i.refund(refund_amount, now)?,
                    HydratedIntent::PartiallyCaptured(i) => i.refund(refund_amount, now)?,
                    HydratedIntent::PartiallyRefunded(i) => i.refund(refund_amount, now)?,
                    other => {
                        return Err(PaymentServiceError::InvalidIntentState {
                            intent_id: current_row.id,
                            current_status: other.status(),
                            expected: "CAPTURED, PARTIALLY_CAPTURED, or PARTIALLY_REFUNDED",
                        });
                    }
                };

                let (snapshot, new_status) = match &ref_outcome {
                    RefundOutcome::Full(i) => (i.to_snapshot(), PaymentIntentStatus::Refunded),
                    RefundOutcome::Partial(i) => {
                        (i.to_snapshot(), PaymentIntentStatus::PartiallyRefunded)
                    }
                };
                update_intent_optimistic(&mut tx2, &snapshot, new_status, None).await?;

                let merch_accounts =
                    ensure_merchant_accounts(&mut tx2, current_row.merchant_id, currency).await?;
                let refund_journal_id = LedgerJournalId::new();
                let bucket = select_bucket(refund_journal_id);
                let sys_accounts =
                    resolve_system_accounts(&mut tx2, &provider_id, currency, bucket).await?;
                let draft = build_refund_journal(
                    JournalContext {
                        journal_id: refund_journal_id,
                        idempotency_key: format!("refund:{}:{}", current_row.id, refund_row.id),
                        payment_intent_id: current_row.id,
                        currency,
                        description: format!(
                            "Refund {} for intent {}",
                            refund_row.id, current_row.id
                        ),
                    },
                    refund_amount,
                    merch_accounts,
                    sys_accounts.acq_receivable_id,
                );
                post_journal(&mut tx2, draft).await?;

                enqueue_event(
                    &mut tx2,
                    current_row.merchant_id,
                    "refund.succeeded",
                    refund_row.id.into_uuid(),
                    serde_json::json!({
                        "refund_id": refund_row.id,
                        "payment_intent_id": current_row.id,
                        "merchant_id": current_row.merchant_id,
                        "amount_minor": refund_amount.get(),
                        "currency": currency.as_str(),
                        "intent_status": new_status.as_str(),
                    }),
                )
                .await?;
            }
            ConnectorOutcome::HardDeclined { code, message, .. }
            | ConnectorOutcome::SoftDeclined { code, message, .. } => {
                update_refund_status(&mut *tx2, refund_row.id, RefundStatus::Failed, None).await?;
                enqueue_event(
                    &mut tx2,
                    current_row.merchant_id,
                    "refund.failed",
                    refund_row.id.into_uuid(),
                    serde_json::json!({
                        "refund_id": refund_row.id,
                        "payment_intent_id": current_row.id,
                        "merchant_id": current_row.merchant_id,
                        "code": code.as_str(),
                        "message": message,
                    }),
                )
                .await?;
                tx2.commit().await?;
                return Err(PaymentServiceError::UpstreamDeclined { code, message });
            }
            ConnectorOutcome::TimeoutAmbiguous { reason, .. } => {
                return Err(PaymentServiceError::TimeoutAmbiguous { reason });
            }
            other => {
                return Err(PaymentServiceError::TimeoutAmbiguous {
                    reason: format!("unexpected refund outcome: {other:?}"),
                });
            }
        }

        let updated_intent =
            load_intent_scoped(&mut *tx2, current_row.id, input.merchant_id).await?;
        let updated_refund = load_refund_by_id(&mut *tx2, refund_row.id).await?;
        tx2.commit().await?;

        Ok(RefundResult {
            refund: updated_refund,
            intent: updated_intent,
        })
    }

    /// Resolves an `UNKNOWN_PENDING_RECON` payment intent using an authoritative [`ReconciliationProof`].
    pub async fn resolve_unknown_intent(
        &self,
        intent_id: PaymentIntentId,
        proof: &ReconciliationProof,
    ) -> Result<PaymentIntentRow, PaymentServiceError> {
        let mut tx = self.pool.begin().await?;
        let row = load_intent_by_id(&mut *tx, intent_id)
            .await?
            .ok_or(PaymentServiceError::IntentNotFound(intent_id))?;

        let HydratedIntent::UnknownPendingRecon(unknown_intent) = row.to_hydrated()? else {
            return Err(PaymentServiceError::InvalidIntentState {
                intent_id: row.id,
                current_status: row.status,
                expected: "UNKNOWN_PENDING_RECON",
            });
        };

        let merchant = get_merchant(&mut *tx, row.merchant_id)
            .await?
            .ok_or(PaymentServiceError::MerchantNotFound(row.merchant_id))?;

        let attempts = list_attempts_for_intent(&mut *tx, intent_id).await?;
        let (target_attempt_id, provider_id) = match &proof.source {
            ReconProofSource::PopInquiry {
                provider_id,
                attempt_id,
                ..
            } => (Some(*attempt_id), provider_id.clone()),
            ReconProofSource::ManualOperator {
                operator_id,
                ticket_ref,
                notes,
            } => {
                append_audit_log(
                    &mut *tx,
                    &AuditEntry {
                        actor_user_id: Some(*operator_id),
                        actor_role: "OPS_ADMIN".to_owned(),
                        actor_ip: None,
                        actor_user_agent: None,
                        action: "recon.manual_resolved".to_owned(),
                        resource_type: "payment_intent".to_owned(),
                        resource_id: Some(intent_id.to_string()),
                        diff: serde_json::json!({
                            "ticket_ref": ticket_ref,
                            "notes": notes,
                            "resolution": &proof.resolution,
                        }),
                    },
                )
                .await?;
                let last_attempt = attempts.last();
                (
                    last_attempt.map(|a| a.id),
                    last_attempt.map_or_else(
                        || pop_simulator::PROVIDER_PRIMARY.to_owned(),
                        |a| a.provider_id.clone(),
                    ),
                )
            }
        };

        let pop_cost_cfg = find_pop_config(&mut *tx, &provider_id).await?;
        let now = OffsetDateTime::now_utc();
        let currency = unknown_intent.currency();
        let full_amount = unknown_intent.amount();
        let resolved = unknown_intent.resolve(proof, now)?;
        let existing_auth_hold = find_auth_hold_journal(&mut tx, intent_id).await?;

        match resolved {
            ReconResolvedIntent::Authorized(auth_intent) => {
                let snap = auth_intent.to_snapshot();
                update_intent_optimistic(&mut tx, &snap, PaymentIntentStatus::Authorized, None)
                    .await?;

                if let (
                    Some(attempt_id),
                    domain::intent::ReconResolution::Authorized {
                        pop_reference,
                        auth_code,
                    },
                ) = (target_attempt_id, &proof.resolution)
                {
                    update_attempt(
                        &mut *tx,
                        &UpdatePaymentAttempt {
                            id: attempt_id,
                            status: PaymentAttemptStatus::Authorized,
                            pop_reference: Some(pop_reference.clone()),
                            auth_code: auth_code.clone(),
                            canonical_decline_code: None,
                            raw_provider_code: None,
                            latency_ms: None,
                        },
                    )
                    .await?;
                }

                if existing_auth_hold.is_none() {
                    let merch_accounts =
                        ensure_merchant_accounts(&mut tx, merchant.id, currency).await?;
                    let hold_id = LedgerJournalId::new();
                    let bucket = select_bucket(hold_id);
                    let sys_accounts =
                        resolve_system_accounts(&mut tx, &provider_id, currency, bucket).await?;
                    let draft = build_auth_hold_journal(
                        JournalContext {
                            journal_id: hold_id,
                            idempotency_key: format!("auth_hold:{intent_id}:recon:{hold_id}"),
                            payment_intent_id: intent_id,
                            currency,
                            description: format!("Reconciled auth hold for {intent_id}"),
                        },
                        full_amount,
                        merch_accounts,
                        sys_accounts,
                    );
                    post_journal(&mut tx, draft).await?;
                }

                enqueue_event(
                    &mut tx,
                    merchant.id,
                    "payment_intent.authorized",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Authorized.as_str(),
                        "reconciled": true,
                    }),
                )
                .await?;
            }
            ReconResolvedIntent::Captured(cap_intent) => {
                let snap = cap_intent.to_snapshot();
                let captured_pos = snap
                    .captured_amount
                    .into_positive()
                    .map_err(PaymentServiceError::Money)?;
                update_intent_optimistic(&mut tx, &snap, PaymentIntentStatus::Captured, None)
                    .await?;

                self.post_reconciled_capture(
                    &mut tx,
                    ReconciledCaptureParams {
                        intent_id,
                        merchant: &merchant,
                        provider_id: &provider_id,
                        pop_cost_cfg: pop_cost_cfg.as_ref(),
                        target_attempt_id,
                        resolution: &proof.resolution,
                        full_amount,
                        captured_amount: captured_pos,
                        currency,
                        final_status: PaymentIntentStatus::Captured,
                        existing_auth_hold,
                    },
                )
                .await?;
            }
            ReconResolvedIntent::PartiallyCaptured(part_intent) => {
                let snap = part_intent.to_snapshot();
                let captured_pos = snap
                    .captured_amount
                    .into_positive()
                    .map_err(PaymentServiceError::Money)?;
                update_intent_optimistic(
                    &mut tx,
                    &snap,
                    PaymentIntentStatus::PartiallyCaptured,
                    None,
                )
                .await?;

                self.post_reconciled_capture(
                    &mut tx,
                    ReconciledCaptureParams {
                        intent_id,
                        merchant: &merchant,
                        provider_id: &provider_id,
                        pop_cost_cfg: pop_cost_cfg.as_ref(),
                        target_attempt_id,
                        resolution: &proof.resolution,
                        full_amount,
                        captured_amount: captured_pos,
                        currency,
                        final_status: PaymentIntentStatus::PartiallyCaptured,
                        existing_auth_hold,
                    },
                )
                .await?;
            }
            ReconResolvedIntent::Voided(void_intent) => {
                let snap = void_intent.to_snapshot();
                update_intent_optimistic(&mut tx, &snap, PaymentIntentStatus::Voided, None).await?;

                if let (
                    Some(attempt_id),
                    domain::intent::ReconResolution::Voided { pop_reference },
                ) = (target_attempt_id, &proof.resolution)
                {
                    update_attempt(
                        &mut *tx,
                        &UpdatePaymentAttempt {
                            id: attempt_id,
                            status: PaymentAttemptStatus::Voided,
                            pop_reference: Some(pop_reference.clone()),
                            auth_code: None,
                            canonical_decline_code: None,
                            raw_provider_code: None,
                            latency_ms: None,
                        },
                    )
                    .await?;
                }

                if let Some((auth_hold_id, auth_acq_receivable)) = existing_auth_hold {
                    let merch_accounts =
                        ensure_merchant_accounts(&mut tx, merchant.id, currency).await?;
                    let void_journal_id = LedgerJournalId::new();
                    let draft = build_auth_void_journal(
                        JournalContext {
                            journal_id: void_journal_id,
                            idempotency_key: format!(
                                "auth_void:{intent_id}:recon:{void_journal_id}"
                            ),
                            payment_intent_id: intent_id,
                            currency,
                            description: format!("Reconciled auth void for {intent_id}"),
                        },
                        auth_hold_id,
                        full_amount,
                        merch_accounts,
                        auth_acq_receivable,
                    );
                    post_journal(&mut tx, draft).await?;
                }

                enqueue_event(
                    &mut tx,
                    merchant.id,
                    "payment_intent.voided",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Voided.as_str(),
                        "reconciled": true,
                    }),
                )
                .await?;
            }
            ReconResolvedIntent::Failed(failed_intent) => {
                let snap = failed_intent.to_snapshot();
                update_intent_optimistic(&mut tx, &snap, PaymentIntentStatus::Failed, None).await?;

                if let (Some(attempt_id), domain::intent::ReconResolution::Failed { code, .. }) =
                    (target_attempt_id, &proof.resolution)
                {
                    update_attempt(
                        &mut *tx,
                        &UpdatePaymentAttempt {
                            id: attempt_id,
                            status: PaymentAttemptStatus::HardDeclined,
                            pop_reference: None,
                            auth_code: None,
                            canonical_decline_code: Some(*code),
                            raw_provider_code: None,
                            latency_ms: None,
                        },
                    )
                    .await?;
                }

                enqueue_event(
                    &mut tx,
                    merchant.id,
                    "payment_intent.failed",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Failed.as_str(),
                        "failure_code": snap.last_decline_code.map(|c| c.as_str()),
                        "failure_message": snap.failure_reason,
                        "reconciled": true,
                    }),
                )
                .await?;
            }
        }

        let updated = load_intent_by_id(&mut *tx, intent_id)
            .await?
            .ok_or(PaymentServiceError::IntentNotFound(intent_id))?;
        tx.commit().await?;
        Ok(updated)
    }

    async fn finalize_authorization_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        params: FinalizeAuthParams<'_>,
    ) -> Result<(), PaymentServiceError> {
        let FinalizeAuthParams {
            authorizing,
            merchant,
            pop_cfg,
            attempt_id,
            outcome,
            merch_accounts,
            now,
        } = params;
        let intent_id = authorizing.id();
        let currency = authorizing.currency();
        let amount = authorizing.amount();

        match outcome {
            ConnectorOutcome::Authorized {
                pop_reference,
                auth_code,
                latency_ms,
            } => {
                update_attempt(
                    &mut **tx,
                    &UpdatePaymentAttempt {
                        id: attempt_id,
                        status: PaymentAttemptStatus::Authorized,
                        pop_reference: Some(pop_reference.clone()),
                        auth_code: auth_code.clone(),
                        canonical_decline_code: None,
                        raw_provider_code: None,
                        latency_ms: Some(clamp_latency(latency_ms)),
                    },
                )
                .await?;

                let authorized = authorizing.authorize(now);
                update_intent_optimistic(
                    tx,
                    &authorized.to_snapshot(),
                    PaymentIntentStatus::Authorized,
                    None,
                )
                .await?;

                let hold_journal_id = LedgerJournalId::new();
                let bucket = select_bucket(hold_journal_id);
                let sys_accounts =
                    resolve_system_accounts(tx, &pop_cfg.provider_id, currency, bucket).await?;
                let draft = build_auth_hold_journal(
                    JournalContext {
                        journal_id: hold_journal_id,
                        idempotency_key: format!("auth_hold:{intent_id}:{attempt_id}"),
                        payment_intent_id: intent_id,
                        currency,
                        description: format!("Authorization hold for intent {intent_id}"),
                    },
                    amount,
                    merch_accounts,
                    sys_accounts,
                );
                post_journal(tx, draft).await?;

                enqueue_event(
                    tx,
                    merchant.id,
                    "payment_intent.authorized",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Authorized.as_str(),
                        "amount_minor": amount.get(),
                        "currency": currency.as_str(),
                        "provider_id": pop_cfg.provider_id,
                        "pop_reference": pop_reference,
                        "auth_code": auth_code,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::Captured {
                pop_reference,
                auth_code,
                latency_ms,
            } => {
                update_attempt(
                    &mut **tx,
                    &UpdatePaymentAttempt {
                        id: attempt_id,
                        status: PaymentAttemptStatus::Captured,
                        pop_reference: Some(pop_reference.clone()),
                        auth_code: auth_code.clone(),
                        canonical_decline_code: None,
                        raw_provider_code: None,
                        latency_ms: Some(clamp_latency(latency_ms)),
                    },
                )
                .await?;

                let captured = authorizing.capture_immediately(now);
                update_intent_optimistic(
                    tx,
                    &captured.to_snapshot(),
                    PaymentIntentStatus::Captured,
                    None,
                )
                .await?;

                let hold_journal_id = LedgerJournalId::new();
                let hold_bucket = select_bucket(hold_journal_id);
                let hold_sys_accounts =
                    resolve_system_accounts(tx, &pop_cfg.provider_id, currency, hold_bucket)
                        .await?;
                let hold_draft = build_auth_hold_journal(
                    JournalContext {
                        journal_id: hold_journal_id,
                        idempotency_key: format!("auth_hold:{intent_id}:{attempt_id}"),
                        payment_intent_id: intent_id,
                        currency,
                        description: format!("Auto-capture auth hold for intent {intent_id}"),
                    },
                    amount,
                    merch_accounts,
                    hold_sys_accounts,
                );

                let release_journal_id = LedgerJournalId::new();
                let release_draft = build_auth_release_journal(
                    JournalContext {
                        journal_id: release_journal_id,
                        idempotency_key: format!("auth_release:{intent_id}:{attempt_id}"),
                        payment_intent_id: intent_id,
                        currency,
                        description: format!("Auto-capture auth release for intent {intent_id}"),
                    },
                    hold_journal_id,
                    amount,
                    merch_accounts,
                    hold_sys_accounts.acq_receivable_id,
                );

                let cap_draft = build_capture_settlement_draft(
                    tx,
                    CaptureJournalParams {
                        intent_id,
                        idempotency_key: &format!("capture:{intent_id}:{attempt_id}"),
                        gross: amount,
                        currency,
                        merchant,
                        provider_id: &pop_cfg.provider_id,
                        pop_cost_cfg: Some(pop_cfg),
                        merch_accounts,
                        sys_accounts: Some(hold_sys_accounts),
                    },
                )
                .await?;

                post_journals(tx, vec![hold_draft, release_draft, cap_draft]).await?;

                enqueue_event(
                    tx,
                    merchant.id,
                    "payment_intent.succeeded",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Captured.as_str(),
                        "amount_minor": amount.get(),
                        "captured_amount_minor": amount.get(),
                        "currency": currency.as_str(),
                        "provider_id": pop_cfg.provider_id,
                        "pop_reference": pop_reference,
                        "auth_code": auth_code,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::Requires3ds {
                pop_reference,
                challenge_url,
                pareq,
                latency_ms,
            } => {
                update_attempt(
                    &mut **tx,
                    &UpdatePaymentAttempt {
                        id: attempt_id,
                        status: PaymentAttemptStatus::Requires3ds,
                        pop_reference: Some(pop_reference.clone()),
                        auth_code: None,
                        canonical_decline_code: None,
                        raw_provider_code: None,
                        latency_ms: Some(clamp_latency(latency_ms)),
                    },
                )
                .await?;

                let next_action = serde_json::json!({
                    "type": "redirect_to_url",
                    "redirect_to_url": {
                        "url": challenge_url,
                        "pareq": pareq,
                        "pop_reference": pop_reference,
                    }
                });
                let requires_action = authorizing.require_action(now);
                update_intent_optimistic(
                    tx,
                    &requires_action.to_snapshot(),
                    PaymentIntentStatus::RequiresAction,
                    Some(&next_action),
                )
                .await?;

                enqueue_event(
                    tx,
                    merchant.id,
                    "payment_intent.requires_action",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::RequiresAction.as_str(),
                        "next_action": next_action,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::SoftDeclined {
                code,
                raw_code,
                message,
                latency_ms,
                ..
            } => {
                update_attempt(
                    &mut **tx,
                    &UpdatePaymentAttempt {
                        id: attempt_id,
                        status: PaymentAttemptStatus::SoftDeclined,
                        pop_reference: None,
                        auth_code: None,
                        canonical_decline_code: Some(code),
                        raw_provider_code: Some(raw_code),
                        latency_ms: Some(clamp_latency(latency_ms)),
                    },
                )
                .await?;

                let failed = authorizing.fail(code, message.clone(), now);
                update_intent_optimistic(
                    tx,
                    &failed.to_snapshot(),
                    PaymentIntentStatus::Failed,
                    None,
                )
                .await?;

                enqueue_event(
                    tx,
                    merchant.id,
                    "payment_intent.failed",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Failed.as_str(),
                        "failure_code": code.as_str(),
                        "failure_message": message,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::HardDeclined {
                code,
                raw_code,
                message,
                latency_ms,
            } => {
                update_attempt(
                    &mut **tx,
                    &UpdatePaymentAttempt {
                        id: attempt_id,
                        status: PaymentAttemptStatus::HardDeclined,
                        pop_reference: None,
                        auth_code: None,
                        canonical_decline_code: Some(code),
                        raw_provider_code: Some(raw_code),
                        latency_ms: Some(clamp_latency(latency_ms)),
                    },
                )
                .await?;

                let failed = authorizing.fail(code, message.clone(), now);
                update_intent_optimistic(
                    tx,
                    &failed.to_snapshot(),
                    PaymentIntentStatus::Failed,
                    None,
                )
                .await?;

                enqueue_event(
                    tx,
                    merchant.id,
                    "payment_intent.failed",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::Failed.as_str(),
                        "failure_code": code.as_str(),
                        "failure_message": message,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::TimeoutAmbiguous { reason, latency_ms } => {
                update_attempt(
                    &mut **tx,
                    &UpdatePaymentAttempt {
                        id: attempt_id,
                        status: PaymentAttemptStatus::TimeoutAmbiguous,
                        pop_reference: None,
                        auth_code: None,
                        canonical_decline_code: None,
                        raw_provider_code: None,
                        latency_ms: Some(clamp_latency(latency_ms)),
                    },
                )
                .await?;

                let unknown = authorizing.mark_unknown_pending_recon(now);
                update_intent_optimistic(
                    tx,
                    &unknown.to_snapshot(),
                    PaymentIntentStatus::UnknownPendingRecon,
                    None,
                )
                .await?;

                enqueue_event(
                    tx,
                    merchant.id,
                    "payment_intent.pending_reconciliation",
                    intent_id.into_uuid(),
                    serde_json::json!({
                        "payment_intent_id": intent_id,
                        "merchant_id": merchant.id,
                        "status": PaymentIntentStatus::UnknownPendingRecon.as_str(),
                        "attempt_id": attempt_id,
                        "provider_id": pop_cfg.provider_id,
                        "reason": reason,
                    }),
                )
                .await?;
            }
            ConnectorOutcome::Voided { .. } | ConnectorOutcome::Refunded { .. } => {
                return Err(PaymentServiceError::TimeoutAmbiguous {
                    reason: "unexpected non-authorization outcome from connector".to_owned(),
                });
            }
        }

        Ok(())
    }

    async fn post_reconciled_capture(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        params: ReconciledCaptureParams<'_>,
    ) -> Result<(), PaymentServiceError> {
        let ReconciledCaptureParams {
            intent_id,
            merchant,
            provider_id,
            pop_cost_cfg,
            target_attempt_id,
            resolution,
            full_amount,
            captured_amount,
            currency,
            final_status,
            existing_auth_hold,
        } = params;
        if let (
            Some(attempt_id),
            domain::intent::ReconResolution::Captured {
                pop_reference,
                auth_code,
                ..
            },
        ) = (target_attempt_id, resolution)
        {
            update_attempt(
                &mut **tx,
                &UpdatePaymentAttempt {
                    id: attempt_id,
                    status: PaymentAttemptStatus::Captured,
                    pop_reference: Some(pop_reference.clone()),
                    auth_code: auth_code.clone(),
                    canonical_decline_code: None,
                    raw_provider_code: None,
                    latency_ms: None,
                },
            )
            .await?;
        }

        let merch_accounts = ensure_merchant_accounts(tx, merchant.id, currency).await?;
        let mut drafts: Vec<JournalDraft> = Vec::with_capacity(3);
        let mut resolved_hold_sys: Option<SystemLedgerAccounts> = None;
        match existing_auth_hold {
            Some((hold_id, acq_receivable_id)) => {
                let release_id = LedgerJournalId::new();
                drafts.push(build_auth_release_journal(
                    JournalContext {
                        journal_id: release_id,
                        idempotency_key: format!("auth_release:{intent_id}:recon:{release_id}"),
                        payment_intent_id: intent_id,
                        currency,
                        description: format!("Reconciled auth release for {intent_id}"),
                    },
                    hold_id,
                    captured_amount,
                    merch_accounts,
                    acq_receivable_id,
                ));
            }
            None => {
                let hold_id = LedgerJournalId::new();
                let hold_bucket = select_bucket(hold_id);
                let hold_sys =
                    resolve_system_accounts(tx, provider_id, currency, hold_bucket).await?;
                drafts.push(build_auth_hold_journal(
                    JournalContext {
                        journal_id: hold_id,
                        idempotency_key: format!("auth_hold:{intent_id}:recon:{hold_id}"),
                        payment_intent_id: intent_id,
                        currency,
                        description: format!("Reconciled auth hold for {intent_id}"),
                    },
                    full_amount,
                    merch_accounts,
                    hold_sys,
                ));

                let release_id = LedgerJournalId::new();
                drafts.push(build_auth_release_journal(
                    JournalContext {
                        journal_id: release_id,
                        idempotency_key: format!("auth_release:{intent_id}:recon:{release_id}"),
                        payment_intent_id: intent_id,
                        currency,
                        description: format!("Reconciled auth release for {intent_id}"),
                    },
                    hold_id,
                    captured_amount,
                    merch_accounts,
                    hold_sys.acq_receivable_id,
                ));
                resolved_hold_sys = Some(hold_sys);
            }
        }

        let cap_journal_id = LedgerJournalId::new();
        let cap_draft = build_capture_settlement_draft(
            tx,
            CaptureJournalParams {
                intent_id,
                idempotency_key: &format!("capture:{intent_id}:recon:{cap_journal_id}"),
                gross: captured_amount,
                currency,
                merchant,
                provider_id,
                pop_cost_cfg,
                merch_accounts,
                sys_accounts: resolved_hold_sys,
            },
        )
        .await?;
        drafts.push(cap_draft);
        post_journals(tx, drafts).await?;

        enqueue_event(
            tx,
            merchant.id,
            "payment_intent.succeeded",
            intent_id.into_uuid(),
            serde_json::json!({
                "payment_intent_id": intent_id,
                "merchant_id": merchant.id,
                "status": final_status.as_str(),
                "captured_amount_minor": captured_amount.get(),
                "currency": currency.as_str(),
                "reconciled": true,
            }),
        )
        .await?;

        Ok(())
    }

    async fn select_permitted_primary(
        &self,
        candidates: Vec<SelectedPop>,
        currency: Currency,
    ) -> Result<(SelectedPop, Vec<SelectedPop>), PaymentServiceError> {
        let mut iter = candidates.into_iter();
        while let Some(candidate) = iter.next() {
            if self
                .router
                .acquire_permit(&candidate.config.provider_id)
                .await
            {
                return Ok((candidate, iter.collect()));
            }
        }
        Err(PaymentServiceError::NoHealthyPopAvailable { currency })
    }

    async fn select_permitted_fallback(&self, fallbacks: Vec<SelectedPop>) -> Option<SelectedPop> {
        for candidate in fallbacks {
            if self
                .router
                .acquire_permit(&candidate.config.provider_id)
                .await
            {
                return Some(candidate);
            }
        }
        None
    }
}

async fn dispatch_authorize(
    connector: &Arc<dyn ProcessorConnector>,
    req: &AuthRequest,
    circuit_breakers: &CircuitBreakerRegistry,
) -> Result<ConnectorOutcome, PaymentServiceError> {
    let (res, elapsed_ms) = timed(connector.authorize(req)).await;
    let outcome = match res {
        Ok(outcome) => outcome,
        Err(err) => outcome_from_error(err, elapsed_ms)?,
    };
    update_circuit_breaker(connector.provider_id(), &outcome, circuit_breakers).await;
    Ok(outcome)
}

async fn dispatch_capture(
    connector: &Arc<dyn ProcessorConnector>,
    req: &CaptureRequest,
    circuit_breakers: &CircuitBreakerRegistry,
) -> Result<ConnectorOutcome, PaymentServiceError> {
    let (res, elapsed_ms) = timed(connector.capture(req)).await;
    let outcome = match res {
        Ok(outcome) => outcome,
        Err(err) => outcome_from_error(err, elapsed_ms)?,
    };
    update_circuit_breaker(connector.provider_id(), &outcome, circuit_breakers).await;
    Ok(outcome)
}

async fn dispatch_void(
    connector: &Arc<dyn ProcessorConnector>,
    req: &VoidRequest,
    circuit_breakers: &CircuitBreakerRegistry,
) -> Result<ConnectorOutcome, PaymentServiceError> {
    let (res, elapsed_ms) = timed(connector.void(req)).await;
    let outcome = match res {
        Ok(outcome) => outcome,
        Err(err) => outcome_from_error(err, elapsed_ms)?,
    };
    update_circuit_breaker(connector.provider_id(), &outcome, circuit_breakers).await;
    Ok(outcome)
}

async fn dispatch_refund(
    connector: &Arc<dyn ProcessorConnector>,
    req: &RefundRequest,
    circuit_breakers: &CircuitBreakerRegistry,
) -> Result<ConnectorOutcome, PaymentServiceError> {
    let (res, elapsed_ms) = timed(connector.refund(req)).await;
    let outcome = match res {
        Ok(outcome) => outcome,
        Err(err) => outcome_from_error(err, elapsed_ms)?,
    };
    update_circuit_breaker(connector.provider_id(), &outcome, circuit_breakers).await;
    Ok(outcome)
}

async fn update_circuit_breaker(
    provider_id: &str,
    outcome: &ConnectorOutcome,
    circuit_breakers: &CircuitBreakerRegistry,
) {
    match outcome {
        ConnectorOutcome::TimeoutAmbiguous { reason, .. } => {
            circuit_breakers
                .record_timeout_failure(provider_id, reason)
                .await;
        }
        ConnectorOutcome::Authorized { .. }
        | ConnectorOutcome::Captured { .. }
        | ConnectorOutcome::Voided { .. }
        | ConnectorOutcome::Refunded { .. }
        | ConnectorOutcome::Requires3ds { .. }
        | ConnectorOutcome::SoftDeclined { .. }
        | ConnectorOutcome::HardDeclined { .. } => {
            circuit_breakers.record_success(provider_id).await;
        }
    }
}

struct FinalizeAuthParams<'a> {
    authorizing: PaymentIntent<Authorizing>,
    merchant: &'a MerchantRow,
    pop_cfg: &'a PopConfigRow,
    attempt_id: PaymentAttemptId,
    outcome: ConnectorOutcome,
    merch_accounts: MerchantLedgerAccounts,
    now: OffsetDateTime,
}

struct ReconciledCaptureParams<'a> {
    intent_id: PaymentIntentId,
    merchant: &'a MerchantRow,
    provider_id: &'a str,
    pop_cost_cfg: Option<&'a PopConfigRow>,
    target_attempt_id: Option<PaymentAttemptId>,
    resolution: &'a domain::intent::ReconResolution,
    full_amount: PositiveMinorUnits,
    captured_amount: PositiveMinorUnits,
    currency: Currency,
    final_status: PaymentIntentStatus,
    existing_auth_hold: Option<(LedgerJournalId, LedgerAccountId)>,
}

struct CaptureJournalParams<'a> {
    intent_id: PaymentIntentId,
    idempotency_key: &'a str,
    gross: PositiveMinorUnits,
    currency: Currency,
    merchant: &'a MerchantRow,
    provider_id: &'a str,
    pop_cost_cfg: Option<&'a PopConfigRow>,
    merch_accounts: MerchantLedgerAccounts,
    sys_accounts: Option<SystemLedgerAccounts>,
}

async fn build_capture_settlement_draft(
    tx: &mut Transaction<'_, Postgres>,
    params: CaptureJournalParams<'_>,
) -> Result<JournalDraft, PaymentServiceError> {
    let CaptureJournalParams {
        intent_id,
        idempotency_key,
        gross,
        currency,
        merchant,
        provider_id,
        pop_cost_cfg,
        merch_accounts,
        sys_accounts,
    } = params;
    let fee_bps = BasisPoints::new(u32::try_from(merchant.fee_bps).unwrap_or(0));
    let fee_fixed = NonNegativeMinorUnits::new(merchant.fee_fixed_minor)?;
    let fee = calculate_fee(gross, fee_bps, fee_fixed)?;

    let (cost_bps_raw, cost_fixed_raw) =
        pop_cost_cfg.map_or((0_i32, 0_i64), |c| (c.cost_bps, c.cost_fixed_minor));
    let cost_bps = BasisPoints::new(u32::try_from(cost_bps_raw).unwrap_or(0));
    let cost_fixed = NonNegativeMinorUnits::new(cost_fixed_raw)?;
    let pop_cost = calculate_fee(gross, cost_bps, cost_fixed)?;

    let journal_id = LedgerJournalId::new();
    let sys_accounts = match sys_accounts {
        Some(existing) => existing,
        None => {
            let bucket = select_bucket(journal_id);
            resolve_system_accounts(tx, provider_id, currency, bucket).await?
        }
    };
    let draft = build_capture_journal(
        JournalContext {
            journal_id,
            idempotency_key: idempotency_key.to_owned(),
            payment_intent_id: intent_id,
            currency,
            description: format!("Settlement capture for intent {intent_id}"),
        },
        CaptureAmounts {
            gross,
            fee,
            pop_cost,
        },
        merch_accounts,
        sys_accounts,
    )?;
    Ok(draft)
}

async fn load_active_merchant<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    merchant_id: MerchantId,
) -> Result<MerchantRow, PaymentServiceError> {
    let merchant = get_merchant(executor, merchant_id)
        .await?
        .ok_or(PaymentServiceError::MerchantNotFound(merchant_id))?;

    match merchant.status {
        MerchantStatus::Active => Ok(merchant),
        MerchantStatus::Suspended => Err(PaymentServiceError::MerchantSuspended(merchant_id)),
        status @ MerchantStatus::Onboarding => Err(PaymentServiceError::MerchantNotActive {
            merchant_id,
            status,
        }),
    }
}

async fn load_intent_scoped<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    intent_id: PaymentIntentId,
    merchant_id: Option<MerchantId>,
) -> Result<PaymentIntentRow, PaymentServiceError> {
    let maybe_row = match merchant_id {
        Some(mid) => load_intent_for_merchant(executor, intent_id, mid).await?,
        None => load_intent_by_id(executor, intent_id).await?,
    };
    maybe_row.ok_or(PaymentServiceError::IntentNotFound(intent_id))
}

fn verify_client_secret_if_present(
    row: &PaymentIntentRow,
    client_secret: Option<&Redacted<String>>,
) -> Result<(), PaymentServiceError> {
    let Some(secret) = client_secret else {
        return Ok(());
    };
    let Some(stored_hash) = row.client_secret_hash.as_ref() else {
        return Err(PaymentServiceError::InvalidClientSecret);
    };
    let candidate = sha256_bytes(secret.expose().as_bytes());
    let stored_slice = stored_hash.expose().as_slice();
    if stored_slice.len() != candidate.len()
        || !bool::from(stored_slice.ct_eq(candidate.as_slice()))
    {
        return Err(PaymentServiceError::InvalidClientSecret);
    }
    Ok(())
}

fn find_winning_attempt(
    attempts: &[PaymentAttemptRow],
    intent_id: PaymentIntentId,
) -> Result<&PaymentAttemptRow, PaymentServiceError> {
    attempts
        .iter()
        .rev()
        .find(|a| {
            matches!(
                a.status,
                PaymentAttemptStatus::Captured | PaymentAttemptStatus::Authorized
            ) && a.pop_reference.is_some()
        })
        .ok_or(PaymentServiceError::MissingPopReference(intent_id))
}

async fn find_pop_config<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    provider_id: &str,
) -> Result<Option<PopConfigRow>, PaymentServiceError> {
    let pops = list_all_pops(executor).await?;
    Ok(pops.into_iter().find(|p| p.provider_id == provider_id))
}

async fn find_auth_hold_journal(
    tx: &mut Transaction<'_, Postgres>,
    intent_id: PaymentIntentId,
) -> Result<Option<(LedgerJournalId, LedgerAccountId)>, PaymentServiceError> {
    let row = sqlx::query!(
        r#"
        SELECT
            lj.id AS journal_id,
            le.account_id AS acq_receivable_id
        FROM ledger_journals lj
        JOIN ledger_entries le ON le.journal_id = lj.id
        JOIN ledger_accounts la ON la.id = le.account_id
        WHERE lj.payment_intent_id = $1
          AND lj.event_type = 'AUTH_HOLD'
          AND le.direction = 'DEBIT'::entry_direction
          AND la.code LIKE 'ACQ:%:RECEIVABLE:%'
        ORDER BY lj.created_at ASC
        LIMIT 1
        "#,
        intent_id.into_uuid()
    )
    .fetch_optional(&mut **tx)
    .await?;

    Ok(row.map(|r| {
        (
            LedgerJournalId::from_uuid(r.journal_id),
            LedgerAccountId::from_uuid(r.acq_receivable_id),
        )
    }))
}

async fn sum_pending_and_succeeded_refunds(
    tx: &mut Transaction<'_, Postgres>,
    intent_id: PaymentIntentId,
) -> Result<NonNegativeMinorUnits, PaymentServiceError> {
    let total = sqlx::query_scalar!(
        r#"
        SELECT COALESCE(SUM(amount_minor), 0)::bigint AS "total!"
        FROM refunds
        WHERE payment_intent_id = $1
          AND status IN ('PENDING'::refund_status, 'SUCCEEDED'::refund_status)
        "#,
        intent_id.into_uuid()
    )
    .fetch_one(&mut **tx)
    .await?;

    Ok(NonNegativeMinorUnits::new(total)?)
}

async fn load_refund_by_id<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    refund_id: RefundId,
) -> Result<RefundRow, PaymentServiceError> {
    let row = sqlx::query!(
        r#"
        SELECT
            id,
            payment_intent_id,
            merchant_id,
            amount_minor,
            currency::text AS "currency!",
            status::text AS "status!",
            reason,
            pop_reference,
            created_at,
            updated_at
        FROM refunds
        WHERE id = $1
        "#,
        refund_id.into_uuid()
    )
    .fetch_optional(executor)
    .await?
    .ok_or(storage::StorageError::NotFound)?;

    let currency: Currency = row.currency.trim().parse()?;
    let status: RefundStatus = row.status.parse()?;
    Ok(RefundRow {
        id: RefundId::from_uuid(row.id),
        payment_intent_id: PaymentIntentId::from_uuid(row.payment_intent_id),
        merchant_id: MerchantId::from_uuid(row.merchant_id),
        amount_minor: row.amount_minor,
        currency,
        status,
        reason: row.reason,
        pop_reference: row.pop_reference,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn generate_client_secret() -> Result<String, PaymentServiceError> {
    let mut bytes = [0_u8; 24];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|err| PaymentServiceError::Crypto(format!("csprng failure: {err}")))?;
    Ok(format!("cs_test_{}", hex::encode(bytes)))
}

fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hasher.finalize().into()
}

fn clamp_latency(latency_ms: u64) -> i32 {
    i32::try_from(latency_ms).unwrap_or(i32::MAX)
}
