//! Reference external PoP adapter implementing [`ProcessorConnector`] for Stripe-compatible APIs.

use std::collections::BTreeMap;

use serde::Deserialize;
use url::Url;

use connector_kit::{
    DirectHttpClient, VaultForwardClient, cvv_placeholder, log_connector_attempt,
    outcome_from_error, pan_placeholder, sanitize_upstream_message, timed,
};
use domain::connector::{
    AuthRequest, BoxFuture, CanonicalDeclineCode, CaptureRequest, ConnectorError, ConnectorOutcome,
    InquiryOutcome, InquiryRequest, ProcessorConnector, RefundRequest, VoidRequest,
};
use domain::intent::CaptureMethod;
use domain::money::PositiveMinorUnits;
use domain::secrets::Redacted;

/// Default Stripe API base URL used in non-test environments.
pub const DEFAULT_STRIPE_BASE_URL: &str = "https://api.stripe.com";

/// Default provider identifier for the Stripe PoP adapter.
pub const DEFAULT_STRIPE_PROVIDER_ID: &str = "pop_stripe";

/// Stripe-compatible [`ProcessorConnector`] routing cardholder-data payloads through [`VaultForwardClient`].
#[derive(Debug, Clone)]
pub struct StripeAdapterConnector {
    provider_id: String,
    base_url: Url,
    api_key: Redacted<String>,
    vault_client: VaultForwardClient,
    direct_client: DirectHttpClient,
}

impl StripeAdapterConnector {
    /// Creates a [`StripeAdapterConnector`] targeting the given `base_url` (e.g. `https://api.stripe.com` or WireMock).
    pub fn new(
        base_url: Url,
        api_key: impl Into<String>,
        vault_client: VaultForwardClient,
    ) -> Result<Self, ConnectorError> {
        let key = api_key.into();
        if key.trim().is_empty() {
            return Err(ConnectorError::Configuration(
                "Stripe API key must not be empty".to_owned(),
            ));
        }
        Ok(Self {
            provider_id: DEFAULT_STRIPE_PROVIDER_ID.to_owned(),
            base_url,
            api_key: Redacted::new(key),
            vault_client,
            direct_client: DirectHttpClient::new()?,
        })
    }

    /// Overrides the `provider_id` returned by [`ProcessorConnector::provider_id`].
    pub fn with_provider_id(
        mut self,
        provider_id: impl Into<String>,
    ) -> Result<Self, ConnectorError> {
        let id = provider_id.into();
        if id.trim().is_empty() {
            return Err(ConnectorError::Configuration(
                "provider_id must not be empty".to_owned(),
            ));
        }
        self.provider_id = id;
        Ok(self)
    }

    /// Overrides the [`DirectHttpClient`] (useful for short-timeout testing).
    #[must_use]
    pub fn with_direct_client(mut self, direct_client: DirectHttpClient) -> Self {
        self.direct_client = direct_client;
        self
    }

    fn endpoint(&self, path: &str) -> Result<Url, ConnectorError> {
        self.base_url.join(path).map_err(|err| {
            ConnectorError::Configuration(format!("invalid Stripe URL path '{path}': {err}"))
        })
    }

    fn auth_headers(&self, idempotency_ref: Option<&str>) -> BTreeMap<String, String> {
        let mut headers = BTreeMap::new();
        headers.insert(
            "Authorization".to_owned(),
            format!("Bearer {}", self.api_key.expose()),
        );
        if let Some(key) = idempotency_ref {
            headers.insert("Idempotency-Key".to_owned(), key.to_owned());
        }
        headers
    }
}

#[derive(Debug, Deserialize)]
struct StripeNextActionRedirect {
    url: String,
}

#[derive(Debug, Deserialize)]
struct StripeNextAction {
    redirect_to_url: Option<StripeNextActionRedirect>,
    #[serde(default)]
    use_stripe_sdk: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct StripePaymentIntentResponse {
    id: String,
    status: String,
    #[serde(default)]
    auth_code: Option<String>,
    #[serde(default)]
    amount_received: Option<i64>,
    #[serde(default)]
    next_action: Option<StripeNextAction>,
    #[serde(default)]
    last_payment_error: Option<StripeErrorBody>,
}

#[derive(Debug, Deserialize)]
struct StripeRefundResponse {
    id: String,
    status: String,
    #[serde(default)]
    failure_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StripeErrorEnvelope {
    error: StripeErrorBody,
}

#[derive(Debug, Deserialize)]
struct StripeErrorBody {
    #[serde(rename = "type", default)]
    error_type: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    decline_code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

impl ProcessorConnector for StripeAdapterConnector {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn authorize<'a>(
        &'a self,
        req: &'a AuthRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            let target_url = self.endpoint("/v1/payment_intents")?;
            let attempt_id_str = req.attempt_id.to_string();
            let headers = self.auth_headers(Some(&attempt_id_str));

            let capture_method = match req.capture_method {
                CaptureMethod::Automatic => "automatic",
                CaptureMethod::Manual => "manual",
            };

            let body = serde_json::json!({
                "amount": req.amount.amount.get(),
                "currency": req.amount.currency.as_str().to_ascii_lowercase(),
                "capture_method": capture_method,
                "confirm": true,
                "payment_method_data": {
                    "type": "card",
                    "card": {
                        "number": pan_placeholder(&req.card.token_id),
                        "cvc": cvv_placeholder(&req.card.token_id),
                        "exp_month": req.card.exp_month,
                        "exp_year": req.card.exp_year,
                    }
                },
                "metadata": {
                    "payment_intent_id": req.payment_intent_id.to_string(),
                    "attempt_id": attempt_id_str,
                    "merchant_id": req.merchant_id.to_string(),
                },
                "three_ds_otp": req.three_ds_otp,
            });

            let (result, latency_ms) =
                timed(
                    self.vault_client
                        .forward_json(&target_url, "POST", headers, body),
                )
                .await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(resp) if resp.status == 429 || resp.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("Stripe returned HTTP {}", resp.status),
                        latency_ms,
                    }
                }
                Ok(resp) if (200..300).contains(&resp.status) => {
                    match resp.deserialize_body::<StripePaymentIntentResponse>() {
                        Err(err) => outcome_from_error(err, latency_ms)?,
                        Ok(pi) => map_stripe_pi_outcome(pi, latency_ms),
                    }
                }
                Ok(resp) => match resp.deserialize_body::<StripeErrorEnvelope>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(env) => map_stripe_error(env.error, latency_ms),
                },
            };

            log_connector_attempt(
                &self.provider_id,
                "authorize",
                &req.attempt_id.to_string(),
                outcome_label(&outcome),
                latency_ms,
            );
            Ok(outcome)
        })
    }

    fn capture<'a>(
        &'a self,
        req: &'a CaptureRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            let path = format!("/v1/payment_intents/{}/capture", req.pop_reference);
            let target_url = self.endpoint(&path)?;
            let attempt_id_str = req.attempt_id.to_string();
            let headers = self.auth_headers(Some(&attempt_id_str));
            let body = serde_json::json!({
                "amount_to_capture": req.amount.amount.get(),
            });

            let (result, latency_ms) =
                timed(self.direct_client.post_json(&target_url, headers, &body)).await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(raw) if raw.status == 429 || raw.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("Stripe capture returned HTTP {}", raw.status),
                        latency_ms,
                    }
                }
                Ok(raw) if (200..300).contains(&raw.status) => {
                    match raw.json::<StripePaymentIntentResponse>() {
                        Err(err) => outcome_from_error(err, latency_ms)?,
                        Ok(pi) if pi.status == "succeeded" => ConnectorOutcome::Captured {
                            pop_reference: pi.id,
                            auth_code: pi.auth_code,
                            latency_ms,
                        },
                        Ok(pi) => ConnectorOutcome::TimeoutAmbiguous {
                            reason: format!("unexpected Stripe capture status: {}", pi.status),
                            latency_ms,
                        },
                    }
                }
                Ok(raw) => match raw.json::<StripeErrorEnvelope>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(env) => map_stripe_error(env.error, latency_ms),
                },
            };

            log_connector_attempt(
                &self.provider_id,
                "capture",
                &req.attempt_id.to_string(),
                outcome_label(&outcome),
                latency_ms,
            );
            Ok(outcome)
        })
    }

    fn void<'a>(
        &'a self,
        req: &'a VoidRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            let path = format!("/v1/payment_intents/{}/cancel", req.pop_reference);
            let target_url = self.endpoint(&path)?;
            let attempt_id_str = req.attempt_id.to_string();
            let headers = self.auth_headers(Some(&attempt_id_str));
            let body = serde_json::json!({
                "cancellation_reason": "requested_by_customer",
            });

            let (result, latency_ms) =
                timed(self.direct_client.post_json(&target_url, headers, &body)).await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(raw) if raw.status == 429 || raw.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("Stripe cancel returned HTTP {}", raw.status),
                        latency_ms,
                    }
                }
                Ok(raw) if (200..300).contains(&raw.status) => {
                    match raw.json::<StripePaymentIntentResponse>() {
                        Err(err) => outcome_from_error(err, latency_ms)?,
                        Ok(pi) if pi.status == "canceled" => ConnectorOutcome::Voided {
                            pop_reference: pi.id,
                            latency_ms,
                        },
                        Ok(pi) => ConnectorOutcome::TimeoutAmbiguous {
                            reason: format!("unexpected Stripe cancel status: {}", pi.status),
                            latency_ms,
                        },
                    }
                }
                Ok(raw) => match raw.json::<StripeErrorEnvelope>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(env) => map_stripe_error(env.error, latency_ms),
                },
            };

            log_connector_attempt(
                &self.provider_id,
                "void",
                &req.attempt_id.to_string(),
                outcome_label(&outcome),
                latency_ms,
            );
            Ok(outcome)
        })
    }

    fn refund<'a>(
        &'a self,
        req: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            let target_url = self.endpoint("/v1/refunds")?;
            let refund_id_str = req.refund_id.to_string();
            let headers = self.auth_headers(Some(&refund_id_str));
            let body = serde_json::json!({
                "payment_intent": req.pop_reference,
                "amount": req.amount.amount.get(),
                "reason": req.reason,
                "metadata": {
                    "refund_id": refund_id_str,
                }
            });

            let (result, latency_ms) =
                timed(self.direct_client.post_json(&target_url, headers, &body)).await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(raw) if raw.status == 429 || raw.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("Stripe refund returned HTTP {}", raw.status),
                        latency_ms,
                    }
                }
                Ok(raw) if (200..300).contains(&raw.status) => {
                    match raw.json::<StripeRefundResponse>() {
                        Err(err) => outcome_from_error(err, latency_ms)?,
                        Ok(re) if re.status == "succeeded" || re.status == "pending" => {
                            ConnectorOutcome::Refunded {
                                pop_reference: re.id,
                                latency_ms,
                            }
                        }
                        Ok(re) => ConnectorOutcome::HardDeclined {
                            code: CanonicalDeclineCode::ProcessingError,
                            raw_code: re
                                .failure_reason
                                .unwrap_or_else(|| "refund_failed".to_owned()),
                            message: "Stripe refund failed".to_owned(),
                            latency_ms,
                        },
                    }
                }
                Ok(raw) => match raw.json::<StripeErrorEnvelope>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(env) => map_stripe_error(env.error, latency_ms),
                },
            };

            log_connector_attempt(
                &self.provider_id,
                "refund",
                &req.refund_id.to_string(),
                outcome_label(&outcome),
                latency_ms,
            );
            Ok(outcome)
        })
    }

    fn inquiry<'a>(
        &'a self,
        req: &'a InquiryRequest,
    ) -> BoxFuture<'a, Result<InquiryOutcome, ConnectorError>> {
        Box::pin(async move {
            let path = match req.pop_reference.as_deref() {
                Some(pop_ref) => format!("/v1/payment_intents/{pop_ref}"),
                None => format!("/v1/payment_intents?attempt_id={}", req.attempt_id),
            };
            let target_url = self.endpoint(&path)?;
            let headers = self.auth_headers(None);

            let raw = self.direct_client.get(&target_url, headers).await?;
            if raw.status == 404 {
                return Ok(InquiryOutcome::Failed {
                    code: CanonicalDeclineCode::ProcessingError,
                    raw_code: "not_found".to_owned(),
                    message: "Stripe payment_intent not found".to_owned(),
                });
            }
            if raw.status == 429 || raw.status >= 500 {
                return Err(ConnectorError::Transport(format!(
                    "Stripe inquiry returned HTTP {}",
                    raw.status
                )));
            }

            let pi = raw.json::<StripePaymentIntentResponse>()?;
            match pi.status.as_str() {
                "requires_capture" => Ok(InquiryOutcome::Authorized {
                    pop_reference: pi.id,
                    auth_code: pi.auth_code,
                }),
                "succeeded" => Ok(InquiryOutcome::Captured {
                    pop_reference: pi.id,
                    auth_code: pi.auth_code,
                    captured_amount: pi
                        .amount_received
                        .and_then(|val| PositiveMinorUnits::new(val).ok()),
                }),
                "canceled" => Ok(InquiryOutcome::Voided {
                    pop_reference: pi.id,
                }),
                "requires_payment_method" => {
                    if let Some(err) = pi.last_payment_error {
                        let raw_code = err
                            .decline_code
                            .as_deref()
                            .or(err.code.as_deref())
                            .unwrap_or("unknown")
                            .to_owned();
                        let code = map_stripe_decline_code(&raw_code);
                        let message = sanitize_upstream_message(
                            err.message.as_deref().unwrap_or("Payment failed upstream"),
                        );
                        Ok(InquiryOutcome::Failed {
                            code,
                            raw_code,
                            message,
                        })
                    } else {
                        Ok(InquiryOutcome::StillPending)
                    }
                }
                "processing" | "requires_action" | "requires_confirmation" => {
                    Ok(InquiryOutcome::StillPending)
                }
                other => Err(ConnectorError::InvalidResponse(format!(
                    "unexpected Stripe inquiry status: {other}"
                ))),
            }
        })
    }
}

fn map_stripe_pi_outcome(pi: StripePaymentIntentResponse, latency_ms: u64) -> ConnectorOutcome {
    match pi.status.as_str() {
        "succeeded" => ConnectorOutcome::Captured {
            pop_reference: pi.id,
            auth_code: pi.auth_code,
            latency_ms,
        },
        "requires_capture" => ConnectorOutcome::Authorized {
            pop_reference: pi.id,
            auth_code: pi.auth_code,
            latency_ms,
        },
        "requires_action" => {
            let challenge_url = pi
                .next_action
                .as_ref()
                .and_then(|na| na.redirect_to_url.as_ref())
                .map(|r| r.url.clone())
                .unwrap_or_else(|| format!("https://hooks.stripe.com/3d_secure_2/{}", pi.id));
            let pareq = pi
                .next_action
                .and_then(|na| na.use_stripe_sdk)
                .map(|v| v.to_string());
            ConnectorOutcome::Requires3ds {
                pop_reference: pi.id,
                challenge_url,
                pareq,
                latency_ms,
            }
        }
        "canceled" => ConnectorOutcome::Voided {
            pop_reference: pi.id,
            latency_ms,
        },
        other => ConnectorOutcome::TimeoutAmbiguous {
            reason: format!("unexpected Stripe PaymentIntent status: {other}"),
            latency_ms,
        },
    }
}

fn map_stripe_error(err: StripeErrorBody, latency_ms: u64) -> ConnectorOutcome {
    if matches!(err.error_type.as_deref(), Some("api_error")) {
        return ConnectorOutcome::TimeoutAmbiguous {
            reason: sanitize_upstream_message(
                err.message
                    .as_deref()
                    .unwrap_or("Stripe internal API error"),
            ),
            latency_ms,
        };
    }

    let raw_code = err
        .decline_code
        .as_deref()
        .or(err.code.as_deref())
        .unwrap_or("unknown")
        .to_owned();
    let code = map_stripe_decline_code(&raw_code);
    let message = sanitize_upstream_message(
        err.message
            .as_deref()
            .unwrap_or("Card declined by Stripe processor"),
    );

    if code.is_retryable_on_other_pop() {
        ConnectorOutcome::SoftDeclined {
            code,
            raw_code,
            message,
            retryable_on_other_pop: true,
            latency_ms,
        }
    } else {
        ConnectorOutcome::HardDeclined {
            code,
            raw_code,
            message,
            latency_ms,
        }
    }
}

/// Maps Stripe `decline_code` / `code` strings to AegisPay's [`CanonicalDeclineCode`].
#[must_use]
pub fn map_stripe_decline_code(raw: &str) -> CanonicalDeclineCode {
    match raw {
        "insufficient_funds" => CanonicalDeclineCode::InsufficientFunds,
        "do_not_honor" => CanonicalDeclineCode::DoNotHonor,
        "expired_card" => CanonicalDeclineCode::ExpiredCard,
        "incorrect_cvc" | "invalid_cvc" => CanonicalDeclineCode::IncorrectCvc,
        "fraudulent" | "merchant_blacklist" | "stolen_card" | "lost_card" => {
            CanonicalDeclineCode::SuspectedFraud
        }
        "issuer_not_available" | "try_again_later" => CanonicalDeclineCode::IssuerUnavailable,
        "processing_error" | "reenter_transaction" => CanonicalDeclineCode::ProcessingError,
        "card_not_supported" | "currency_not_supported" => CanonicalDeclineCode::CardNotSupported,
        "invalid_amount" | "amount_too_large" | "amount_too_small" => {
            CanonicalDeclineCode::InvalidAmount
        }
        "velocity_limit_exceeded"
        | "card_velocity_exceeded"
        | "withdrawal_count_limit_exceeded" => CanonicalDeclineCode::VelocityLimitExceeded,
        "authentication_required" => CanonicalDeclineCode::AuthenticationRequired,
        _ => CanonicalDeclineCode::Unknown,
    }
}

const fn outcome_label(outcome: &ConnectorOutcome) -> &'static str {
    match outcome {
        ConnectorOutcome::Authorized { .. } => "AUTHORIZED",
        ConnectorOutcome::Captured { .. } => "CAPTURED",
        ConnectorOutcome::Voided { .. } => "VOIDED",
        ConnectorOutcome::Refunded { .. } => "REFUNDED",
        ConnectorOutcome::Requires3ds { .. } => "REQUIRES_3DS",
        ConnectorOutcome::SoftDeclined { .. } => "SOFT_DECLINED",
        ConnectorOutcome::HardDeclined { .. } => "HARD_DECLINED",
        ConnectorOutcome::TimeoutAmbiguous { .. } => "TIMEOUT_AMBIGUOUS",
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use domain::ids::{MerchantId, PaymentAttemptId, PaymentIntentId, RefundId, VaultTokenId};
    use domain::intent::{CardBrand, CardSummary};
    use domain::money::{Currency, PositiveMinorUnits, PositiveMoney};

    use super::*;

    fn sample_auth_req(
        capture_method: CaptureMethod,
    ) -> Result<AuthRequest, Box<dyn std::error::Error>> {
        let token_id = VaultTokenId::parse("tok_stripe_test_1")?;
        let card = CardSummary::new(token_id, "424242", "4242", CardBrand::Visa, 12, 2030)?;
        Ok(AuthRequest {
            payment_intent_id: PaymentIntentId::new(),
            attempt_id: PaymentAttemptId::new(),
            merchant_id: MerchantId::new(),
            amount: PositiveMoney::new(PositiveMinorUnits::new(5_000)?, Currency::USD),
            capture_method,
            card,
            idempotency_key: "idem_stripe_1".to_owned(),
            customer_email: None,
            three_ds_otp: None,
        })
    }

    #[tokio::test]
    async fn stripe_adapter_authorize_capture_void_refund_and_inquiry_contract()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        let base_url = Url::parse(&server.uri())?;
        let req = sample_auth_req(CaptureMethod::Manual)?;
        let expected_attempt = req.attempt_id.to_string();

        // Authorize via vault-proxy forward -> Stripe requires_capture
        Mock::given(method("POST"))
            .and(path("/vault/v1/proxy/forward"))
            .and(header("X-Vault-Service-Token", "svc_tok"))
            .and(body_partial_json(serde_json::json!({
                "target_url": format!("{base_url}v1/payment_intents"),
                "method": "POST",
                "body": {
                    "payment_method_data": {
                        "card": {
                            "number": "{{token:tok_stripe_test_1}}",
                            "cvc": "{{cvv:tok_stripe_test_1}}"
                        }
                    }
                }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": 200,
                "body": {
                    "id": "pi_stripe_001",
                    "status": "requires_capture",
                    "auth_code": "STRP01"
                }
            })))
            .mount(&server)
            .await;

        let cap_attempt = PaymentAttemptId::new();
        Mock::given(method("POST"))
            .and(path("/v1/payment_intents/pi_stripe_001/capture"))
            .and(header("Authorization", "Bearer sk_test_stripe_secret"))
            .and(header("Idempotency-Key", cap_attempt.to_string().as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "pi_stripe_001",
                "status": "succeeded",
                "auth_code": "STRP01"
            })))
            .mount(&server)
            .await;

        let refund_id = RefundId::new();
        Mock::given(method("POST"))
            .and(path("/v1/refunds"))
            .and(header("Idempotency-Key", refund_id.to_string().as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "re_stripe_001",
                "status": "succeeded"
            })))
            .mount(&server)
            .await;

        let void_attempt = PaymentAttemptId::new();
        Mock::given(method("POST"))
            .and(path("/v1/payment_intents/pi_stripe_001/cancel"))
            .and(header("Idempotency-Key", void_attempt.to_string().as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "pi_stripe_001",
                "status": "canceled"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/payment_intents/pi_stripe_001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "pi_stripe_001",
                "status": "succeeded",
                "auth_code": "STRP01",
                "amount_received": 5000
            })))
            .mount(&server)
            .await;

        let vault_client = VaultForwardClient::new(base_url.clone(), "svc_tok")?;
        let connector =
            StripeAdapterConnector::new(base_url, "sk_test_stripe_secret", vault_client)?;
        assert_eq!(connector.provider_id(), "pop_stripe");

        // Ensure Debug never leaks sk_test_stripe_secret
        assert!(!format!("{connector:?}").contains("sk_test_stripe_secret"));

        let auth_out = connector.authorize(&req).await?;
        assert!(matches!(
            auth_out,
            ConnectorOutcome::Authorized {
                ref pop_reference,
                auth_code: Some(ref code),
                ..
            } if pop_reference == "pi_stripe_001" && code == "STRP01"
        ));

        let cap_out = connector
            .capture(&CaptureRequest {
                payment_intent_id: req.payment_intent_id,
                attempt_id: cap_attempt,
                pop_reference: "pi_stripe_001".to_owned(),
                amount: req.amount,
                idempotency_key: expected_attempt,
            })
            .await?;
        assert!(matches!(cap_out, ConnectorOutcome::Captured { .. }));

        let ref_out = connector
            .refund(&RefundRequest {
                payment_intent_id: req.payment_intent_id,
                refund_id,
                pop_reference: "pi_stripe_001".to_owned(),
                amount: req.amount,
                reason: Some("requested_by_customer".to_owned()),
                idempotency_key: "ref_1".to_owned(),
            })
            .await?;
        assert!(matches!(
            ref_out,
            ConnectorOutcome::Refunded {
                ref pop_reference,
                ..
            } if pop_reference == "re_stripe_001"
        ));

        let void_out = connector
            .void(&VoidRequest {
                payment_intent_id: req.payment_intent_id,
                attempt_id: void_attempt,
                pop_reference: "pi_stripe_001".to_owned(),
                idempotency_key: "void_1".to_owned(),
            })
            .await?;
        assert!(matches!(void_out, ConnectorOutcome::Voided { .. }));

        let inq_out = connector
            .inquiry(&InquiryRequest {
                payment_intent_id: req.payment_intent_id,
                attempt_id: req.attempt_id,
                pop_reference: Some("pi_stripe_001".to_owned()),
            })
            .await?;
        assert!(matches!(
            inq_out,
            InquiryOutcome::Captured {
                ref pop_reference,
                ..
            } if pop_reference == "pi_stripe_001"
        ));

        Ok(())
    }

    #[tokio::test]
    async fn stripe_adapter_decline_codes_and_ambiguous_failures()
    -> Result<(), Box<dyn std::error::Error>> {
        let cases = [
            (
                "insufficient_funds",
                CanonicalDeclineCode::InsufficientFunds,
                false,
            ),
            ("do_not_honor", CanonicalDeclineCode::DoNotHonor, false),
            ("fraudulent", CanonicalDeclineCode::SuspectedFraud, false),
            (
                "authentication_required",
                CanonicalDeclineCode::AuthenticationRequired,
                false,
            ),
            (
                "issuer_not_available",
                CanonicalDeclineCode::IssuerUnavailable,
                true,
            ),
        ];

        for (stripe_code, expected_canonical, expected_soft) in cases {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/vault/v1/proxy/forward"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "status": 402,
                    "body": {
                        "error": {
                            "type": "card_error",
                            "code": "card_declined",
                            "decline_code": stripe_code,
                            "message": "Your card was declined."
                        }
                    }
                })))
                .mount(&server)
                .await;

            let url = Url::parse(&server.uri())?;
            let connector = StripeAdapterConnector::new(
                url.clone(),
                "sk_test_123",
                VaultForwardClient::new(url, "svc_tok")?,
            )?;
            let req = sample_auth_req(CaptureMethod::Automatic)?;
            let outcome = connector.authorize(&req).await?;

            if expected_soft {
                assert!(matches!(
                    outcome,
                    ConnectorOutcome::SoftDeclined {
                        code,
                        retryable_on_other_pop: true,
                        ..
                    } if code == expected_canonical
                ));
            } else {
                assert!(matches!(
                    outcome,
                    ConnectorOutcome::HardDeclined { code, .. } if code == expected_canonical
                ));
            }
        }

        // HTTP 500, HTTP 429, malformed JSON, and timeout MUST all map to TimeoutAmbiguous
        for (status, body) in [(500, "{}"), (429, "{}"), (200, "{broken")] {
            let server = MockServer::start().await;
            let template = if status == 200 {
                ResponseTemplate::new(200).set_body_string(body)
            } else {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "status": status,
                    "body": { "error": "upstream" }
                }))
            };
            Mock::given(method("POST"))
                .and(path("/vault/v1/proxy/forward"))
                .respond_with(template)
                .mount(&server)
                .await;

            let url = Url::parse(&server.uri())?;
            let connector = StripeAdapterConnector::new(
                url.clone(),
                "sk_test_123",
                VaultForwardClient::new(url, "svc_tok")?,
            )?;
            let req = sample_auth_req(CaptureMethod::Automatic)?;
            let outcome = connector.authorize(&req).await?;
            assert!(
                matches!(outcome, ConnectorOutcome::TimeoutAmbiguous { .. }),
                "expected TimeoutAmbiguous for status={status}, body={body}, got {outcome:?}"
            );
        }

        // Timeout test
        let slow_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/vault/v1/proxy/forward"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(250))
                    .set_body_json(serde_json::json!({"status": 200, "body": {}})),
            )
            .mount(&slow_server)
            .await;

        let slow_url = Url::parse(&slow_server.uri())?;
        let fast_timeout_vault = VaultForwardClient::with_timeout(
            slow_url.clone(),
            "svc_tok",
            Duration::from_millis(40),
        )?;
        let connector = StripeAdapterConnector::new(slow_url, "sk_test_123", fast_timeout_vault)?;
        let req = sample_auth_req(CaptureMethod::Automatic)?;
        let timeout_out = connector.authorize(&req).await?;
        assert!(matches!(
            timeout_out,
            ConnectorOutcome::TimeoutAmbiguous { .. }
        ));

        Ok(())
    }
}
