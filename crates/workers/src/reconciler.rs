//! Timeout reconciliation worker resolving `UNKNOWN_PENDING_RECON` payment intents via PoP inquiry.

use time::OffsetDateTime;

use domain::connector::{ConnectorOutcome, InquiryOutcome, InquiryRequest, VoidRequest};
use domain::ids::PaymentAttemptId;
use domain::intent::{CaptureMethod, ReconProofSource, ReconResolution, ReconciliationProof};
use domain::money::PositiveMinorUnits;
use routing::PaymentService;
use storage::payments::{
    PaymentAttemptRow, PaymentAttemptStatus, PaymentIntentRow, list_attempts_for_intent,
    list_unknown_pending_recon,
};

use crate::WorkerError;

const RECON_BATCH_LIMIT: i64 = 25;

/// Polls `UNKNOWN_PENDING_RECON` payment intents older than `min_age_seconds` and resolves
/// each using upstream PoP inquiry + an authoritative [`ReconciliationProof`].
pub async fn run_reconciler_tick(
    service: &PaymentService,
    min_age_seconds: i64,
) -> Result<usize, WorkerError> {
    let intents =
        list_unknown_pending_recon(service.pool(), min_age_seconds, RECON_BATCH_LIMIT).await?;
    let mut resolved_count = 0_usize;

    for intent in intents {
        match reconcile_single_intent(service, &intent).await {
            Ok(true) => {
                resolved_count += 1;
            }
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(
                    payment_intent_id = %intent.id,
                    merchant_id = %intent.merchant_id,
                    error = %err,
                    "reconciliation tick failed for intent; leaving in UNKNOWN_PENDING_RECON"
                );
            }
        }
    }

    Ok(resolved_count)
}

async fn reconcile_single_intent(
    service: &PaymentService,
    intent: &PaymentIntentRow,
) -> Result<bool, WorkerError> {
    let attempts = list_attempts_for_intent(service.pool(), intent.id).await?;
    let Some(attempt) = select_target_attempt(&attempts) else {
        tracing::warn!(
            payment_intent_id = %intent.id,
            "UNKNOWN_PENDING_RECON intent has no recorded payment attempts; skipping"
        );
        return Ok(false);
    };

    let connector = service.router().connector_for(&attempt.provider_id)?;
    let inquiry_req = InquiryRequest {
        payment_intent_id: intent.id,
        attempt_id: attempt.id,
        pop_reference: attempt.pop_reference.clone(),
    };

    let outcome = connector.inquiry(&inquiry_req).await?;
    let now = OffsetDateTime::now_utc();

    let proof_source = ReconProofSource::PopInquiry {
        provider_id: attempt.provider_id.clone(),
        attempt_id: attempt.id,
        pop_reference: attempt.pop_reference.clone(),
    };

    let resolution = match outcome {
        InquiryOutcome::Authorized {
            pop_reference,
            auth_code,
        } => {
            if now >= intent.expires_at {
                let Some(void_ref) =
                    void_expired_authorization(&connector, intent, attempt, &pop_reference).await
                else {
                    return Ok(false);
                };
                ReconResolution::Voided {
                    pop_reference: void_ref,
                }
            } else if intent.capture_method == CaptureMethod::Automatic {
                let amount = PositiveMinorUnits::new(intent.amount_minor)?;
                ReconResolution::Captured {
                    pop_reference,
                    auth_code,
                    captured_amount: amount,
                }
            } else {
                ReconResolution::Authorized {
                    pop_reference,
                    auth_code,
                }
            }
        }
        InquiryOutcome::Captured {
            pop_reference,
            auth_code,
            captured_amount,
        } => {
            if now >= intent.expires_at {
                let Some(void_ref) =
                    void_expired_authorization(&connector, intent, attempt, &pop_reference).await
                else {
                    return Ok(false);
                };
                ReconResolution::Voided {
                    pop_reference: void_ref,
                }
            } else {
                let amount = match captured_amount {
                    Some(amt) => amt,
                    None => PositiveMinorUnits::new(intent.amount_minor)?,
                };
                ReconResolution::Captured {
                    pop_reference,
                    auth_code,
                    captured_amount: amount,
                }
            }
        }
        InquiryOutcome::Failed { code, message, .. } => ReconResolution::Failed {
            code,
            reason: message,
        },
        InquiryOutcome::Voided { pop_reference } => ReconResolution::Voided { pop_reference },
        InquiryOutcome::StillPending => {
            tracing::debug!(
                payment_intent_id = %intent.id,
                attempt_id = %attempt.id,
                "upstream inquiry still pending; retaining UNKNOWN_PENDING_RECON"
            );
            return Ok(false);
        }
    };

    let proof = ReconciliationProof::new(proof_source, resolution, now);
    let resolved = service.resolve_unknown_intent(intent.id, &proof).await?;

    tracing::info!(
        payment_intent_id = %resolved.id,
        merchant_id = %resolved.merchant_id,
        new_status = %resolved.status,
        provider_id = %attempt.provider_id,
        attempt_id = %attempt.id,
        "reconciled UNKNOWN_PENDING_RECON payment intent"
    );
    Ok(true)
}

fn select_target_attempt(attempts: &[PaymentAttemptRow]) -> Option<&PaymentAttemptRow> {
    attempts
        .iter()
        .rev()
        .find(|a| {
            matches!(
                a.status,
                PaymentAttemptStatus::TimeoutAmbiguous | PaymentAttemptStatus::Pending
            )
        })
        .or_else(|| attempts.last())
}

async fn void_expired_authorization(
    connector: &std::sync::Arc<dyn domain::connector::ProcessorConnector>,
    intent: &PaymentIntentRow,
    attempt: &PaymentAttemptRow,
    pop_reference: &str,
) -> Option<String> {
    let void_attempt_id = PaymentAttemptId::new();
    let req = VoidRequest {
        payment_intent_id: intent.id,
        attempt_id: void_attempt_id,
        pop_reference: pop_reference.to_owned(),
        idempotency_key: format!("recon_void:{}:{}", intent.id, attempt.id),
    };

    match connector.void(&req).await {
        Ok(ConnectorOutcome::Voided { pop_reference, .. }) => Some(pop_reference),
        Ok(other) => {
            tracing::warn!(
                payment_intent_id = %intent.id,
                attempt_id = %attempt.id,
                outcome = ?other,
                "expired intent void returned non-voided outcome; leaving in UNKNOWN_PENDING_RECON"
            );
            None
        }
        Err(err) => {
            tracing::warn!(
                payment_intent_id = %intent.id,
                attempt_id = %attempt.id,
                error = %err,
                "expired intent void failed; leaving in UNKNOWN_PENDING_RECON"
            );
            None
        }
    }
}
