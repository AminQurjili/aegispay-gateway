//! [`ProcessorConnector`] implementation backed by `pop-simulator` and `vault-proxy`.

use std::collections::BTreeMap;

use url::Url;

use connector_kit::{
    DirectHttpClient, VaultForwardClient, cvv_placeholder, log_connector_attempt,
    outcome_from_error, pan_placeholder, sanitize_upstream_message, timed,
};
use domain::connector::{
    AuthRequest, BoxFuture, CanonicalDeclineCode, CaptureRequest, ConnectorError, ConnectorOutcome,
    InquiryOutcome, InquiryRequest, ProcessorConnector, RefundRequest, VoidRequest,
};
use domain::money::PositiveMinorUnits;

use crate::models::{
    PROVIDER_BACKUP, PROVIDER_PRIMARY, SimAuthorizeResponse, SimCaptureResponse,
    SimInquiryResponse, SimRefundResponse, SimVoidResponse,
};

/// Canonical `ProcessorConnector` targeting the deterministic `pop-simulator` HTTP service.
///
/// Cardholder-data-bearing `authorize` calls ALWAYS flow through [`VaultForwardClient`] using
/// opaque `{{token:...}}` and `{{cvv:...}}` placeholders so raw PAN/CVV never traverse core memory.
#[derive(Debug, Clone)]
pub struct PopSimulatorConnector {
    provider_id: String,
    sim_base_url: Url,
    vault_client: VaultForwardClient,
    direct_client: DirectHttpClient,
}

impl PopSimulatorConnector {
    /// Creates a [`PopSimulatorConnector`] for the given `provider_id`.
    pub fn new(
        provider_id: impl Into<String>,
        sim_base_url: Url,
        vault_client: VaultForwardClient,
    ) -> Result<Self, ConnectorError> {
        let provider_id = provider_id.into();
        if provider_id.trim().is_empty() {
            return Err(ConnectorError::Configuration(
                "provider_id must not be empty".to_owned(),
            ));
        }
        Ok(Self {
            provider_id,
            sim_base_url,
            vault_client,
            direct_client: DirectHttpClient::new()?,
        })
    }

    /// Creates a connector configured as `pop_sim_primary`.
    pub fn primary(
        sim_base_url: Url,
        vault_client: VaultForwardClient,
    ) -> Result<Self, ConnectorError> {
        Self::new(PROVIDER_PRIMARY, sim_base_url, vault_client)
    }

    /// Creates a connector configured as `pop_sim_backup`.
    pub fn backup(
        sim_base_url: Url,
        vault_client: VaultForwardClient,
    ) -> Result<Self, ConnectorError> {
        Self::new(PROVIDER_BACKUP, sim_base_url, vault_client)
    }

    /// Creates a connector with a custom [`DirectHttpClient`] (useful for short-timeout tests).
    #[must_use]
    pub fn with_direct_client(
        provider_id: impl Into<String>,
        sim_base_url: Url,
        vault_client: VaultForwardClient,
        direct_client: DirectHttpClient,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            sim_base_url,
            vault_client,
            direct_client,
        }
    }

    fn endpoint(&self, path: &str) -> Result<Url, ConnectorError> {
        self.sim_base_url.join(path).map_err(|err| {
            ConnectorError::Configuration(format!("invalid simulator URL path '{path}': {err}"))
        })
    }
}

impl ProcessorConnector for PopSimulatorConnector {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn authorize<'a>(
        &'a self,
        req: &'a AuthRequest,
    ) -> BoxFuture<'a, Result<ConnectorOutcome, ConnectorError>> {
        Box::pin(async move {
            let target_url = self.endpoint("/sim/v1/authorize")?;
            let attempt_id_str = req.attempt_id.to_string();

            let mut headers = BTreeMap::new();
            headers.insert("Idempotency-Key".to_owned(), attempt_id_str.clone());

            let body = serde_json::json!({
                "attempt_id": attempt_id_str,
                "provider_id": self.provider_id,
                "amount_minor": req.amount.amount.get(),
                "currency": req.amount.currency.as_str(),
                "capture_method": req.capture_method.as_str(),
                "pan": pan_placeholder(&req.card.token_id),
                "cvv": cvv_placeholder(&req.card.token_id),
                "three_ds_otp": req.three_ds_otp,
                "idempotency_key": attempt_id_str,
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
                        reason: format!("simulator returned HTTP {}", resp.status),
                        latency_ms,
                    }
                }
                Ok(resp) => match resp.deserialize_body::<SimAuthorizeResponse>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(dto) => map_authorize_response(dto, latency_ms),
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
            let target_url = self.endpoint("/sim/v1/capture")?;
            let attempt_id_str = req.attempt_id.to_string();

            let mut headers = BTreeMap::new();
            headers.insert("Idempotency-Key".to_owned(), attempt_id_str.clone());

            let body = serde_json::json!({
                "attempt_id": attempt_id_str,
                "pop_reference": req.pop_reference,
                "amount_minor": req.amount.amount.get(),
                "currency": req.amount.currency.as_str(),
                "idempotency_key": attempt_id_str,
            });

            let (result, latency_ms) =
                timed(self.direct_client.post_json(&target_url, headers, &body)).await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(raw) if raw.status == 429 || raw.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("simulator capture returned HTTP {}", raw.status),
                        latency_ms,
                    }
                }
                Ok(raw) => match raw.json::<SimCaptureResponse>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(dto) => {
                        if dto.status == "CAPTURED" {
                            ConnectorOutcome::Captured {
                                pop_reference: dto.pop_reference,
                                auth_code: dto.auth_code,
                                latency_ms,
                            }
                        } else {
                            ConnectorOutcome::HardDeclined {
                                code: parse_decline_code(dto.decline_code.as_deref()),
                                raw_code: dto
                                    .raw_code
                                    .unwrap_or_else(|| "capture_failed".to_owned()),
                                message: sanitize_upstream_message(
                                    dto.message.as_deref().unwrap_or("Capture declined"),
                                ),
                                latency_ms,
                            }
                        }
                    }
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
            let target_url = self.endpoint("/sim/v1/void")?;
            let attempt_id_str = req.attempt_id.to_string();

            let mut headers = BTreeMap::new();
            headers.insert("Idempotency-Key".to_owned(), attempt_id_str.clone());

            let body = serde_json::json!({
                "attempt_id": attempt_id_str,
                "pop_reference": req.pop_reference,
                "idempotency_key": attempt_id_str,
            });

            let (result, latency_ms) =
                timed(self.direct_client.post_json(&target_url, headers, &body)).await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(raw) if raw.status == 429 || raw.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("simulator void returned HTTP {}", raw.status),
                        latency_ms,
                    }
                }
                Ok(raw) => match raw.json::<SimVoidResponse>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(dto) => {
                        if dto.status == "VOIDED" {
                            ConnectorOutcome::Voided {
                                pop_reference: dto.pop_reference,
                                latency_ms,
                            }
                        } else {
                            ConnectorOutcome::HardDeclined {
                                code: parse_decline_code(dto.decline_code.as_deref()),
                                raw_code: dto.raw_code.unwrap_or_else(|| "void_failed".to_owned()),
                                message: sanitize_upstream_message(
                                    dto.message.as_deref().unwrap_or("Void declined"),
                                ),
                                latency_ms,
                            }
                        }
                    }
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
            let target_url = self.endpoint("/sim/v1/refund")?;
            let refund_id_str = req.refund_id.to_string();

            let mut headers = BTreeMap::new();
            headers.insert("Idempotency-Key".to_owned(), refund_id_str.clone());

            let body = serde_json::json!({
                "refund_id": refund_id_str,
                "pop_reference": req.pop_reference,
                "amount_minor": req.amount.amount.get(),
                "currency": req.amount.currency.as_str(),
                "reason": req.reason,
                "idempotency_key": refund_id_str,
            });

            let (result, latency_ms) =
                timed(self.direct_client.post_json(&target_url, headers, &body)).await;

            let outcome = match result {
                Err(err) => outcome_from_error(err, latency_ms)?,
                Ok(raw) if raw.status == 429 || raw.status >= 500 => {
                    ConnectorOutcome::TimeoutAmbiguous {
                        reason: format!("simulator refund returned HTTP {}", raw.status),
                        latency_ms,
                    }
                }
                Ok(raw) => match raw.json::<SimRefundResponse>() {
                    Err(err) => outcome_from_error(err, latency_ms)?,
                    Ok(dto) => {
                        if dto.status == "REFUNDED" {
                            ConnectorOutcome::Refunded {
                                pop_reference: dto.pop_reference,
                                latency_ms,
                            }
                        } else {
                            ConnectorOutcome::HardDeclined {
                                code: parse_decline_code(dto.decline_code.as_deref()),
                                raw_code: dto
                                    .raw_code
                                    .unwrap_or_else(|| "refund_failed".to_owned()),
                                message: sanitize_upstream_message(
                                    dto.message.as_deref().unwrap_or("Refund declined"),
                                ),
                                latency_ms,
                            }
                        }
                    }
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
            let path = format!("/sim/v1/inquiry/{}", req.attempt_id);
            let target_url = self.endpoint(&path)?;

            let raw = self.direct_client.get(&target_url, BTreeMap::new()).await?;
            if raw.status == 429 || raw.status >= 500 {
                return Err(ConnectorError::Transport(format!(
                    "simulator inquiry returned HTTP {}",
                    raw.status
                )));
            }

            let dto = raw.json::<SimInquiryResponse>()?;
            match dto.status.as_str() {
                "AUTHORIZED" => {
                    let pop_reference = dto.pop_reference.ok_or_else(|| {
                        ConnectorError::InvalidResponse(
                            "inquiry AUTHORIZED missing pop_reference".to_owned(),
                        )
                    })?;
                    Ok(InquiryOutcome::Authorized {
                        pop_reference,
                        auth_code: dto.auth_code,
                    })
                }
                "CAPTURED" => {
                    let pop_reference = dto.pop_reference.ok_or_else(|| {
                        ConnectorError::InvalidResponse(
                            "inquiry CAPTURED missing pop_reference".to_owned(),
                        )
                    })?;
                    let captured_amount = dto
                        .captured_amount
                        .and_then(|val| PositiveMinorUnits::new(val).ok());
                    Ok(InquiryOutcome::Captured {
                        pop_reference,
                        auth_code: dto.auth_code,
                        captured_amount,
                    })
                }
                "VOIDED" => {
                    let pop_reference = dto.pop_reference.ok_or_else(|| {
                        ConnectorError::InvalidResponse(
                            "inquiry VOIDED missing pop_reference".to_owned(),
                        )
                    })?;
                    Ok(InquiryOutcome::Voided { pop_reference })
                }
                "FAILED" | "NOT_FOUND" => Ok(InquiryOutcome::Failed {
                    code: parse_decline_code(dto.decline_code.as_deref()),
                    raw_code: dto.raw_code.unwrap_or_else(|| "failed".to_owned()),
                    message: sanitize_upstream_message(
                        dto.message.as_deref().unwrap_or("Upstream inquiry failed"),
                    ),
                }),
                "PENDING" | "REQUIRES_3DS" => Ok(InquiryOutcome::StillPending),
                other => Err(ConnectorError::InvalidResponse(format!(
                    "unexpected inquiry status: {other}"
                ))),
            }
        })
    }
}

fn map_authorize_response(dto: SimAuthorizeResponse, latency_ms: u64) -> ConnectorOutcome {
    match dto.status.as_str() {
        "CAPTURED" => match dto.pop_reference {
            Some(pop_reference) => ConnectorOutcome::Captured {
                pop_reference,
                auth_code: dto.auth_code,
                latency_ms,
            },
            None => ConnectorOutcome::TimeoutAmbiguous {
                reason: "simulator CAPTURED response missing pop_reference".to_owned(),
                latency_ms,
            },
        },
        "AUTHORIZED" => match dto.pop_reference {
            Some(pop_reference) => ConnectorOutcome::Authorized {
                pop_reference,
                auth_code: dto.auth_code,
                latency_ms,
            },
            None => ConnectorOutcome::TimeoutAmbiguous {
                reason: "simulator AUTHORIZED response missing pop_reference".to_owned(),
                latency_ms,
            },
        },
        "REQUIRES_3DS" => match (dto.pop_reference, dto.challenge_url) {
            (Some(pop_reference), Some(challenge_url)) => ConnectorOutcome::Requires3ds {
                pop_reference,
                challenge_url,
                pareq: dto.pareq,
                latency_ms,
            },
            _ => ConnectorOutcome::TimeoutAmbiguous {
                reason: "simulator REQUIRES_3DS missing pop_reference or challenge_url".to_owned(),
                latency_ms,
            },
        },
        "SOFT_DECLINED" => ConnectorOutcome::SoftDeclined {
            code: parse_decline_code(dto.decline_code.as_deref()),
            raw_code: dto.raw_code.unwrap_or_else(|| "soft_declined".to_owned()),
            message: sanitize_upstream_message(
                dto.message.as_deref().unwrap_or("Soft declined by PoP"),
            ),
            retryable_on_other_pop: dto.retryable_on_other_pop,
            latency_ms,
        },
        "HARD_DECLINED" => ConnectorOutcome::HardDeclined {
            code: parse_decline_code(dto.decline_code.as_deref()),
            raw_code: dto.raw_code.unwrap_or_else(|| "hard_declined".to_owned()),
            message: sanitize_upstream_message(
                dto.message.as_deref().unwrap_or("Hard declined by PoP"),
            ),
            latency_ms,
        },
        other => ConnectorOutcome::TimeoutAmbiguous {
            reason: format!("unexpected simulator authorize status: {other}"),
            latency_ms,
        },
    }
}

fn parse_decline_code(raw: Option<&str>) -> CanonicalDeclineCode {
    raw.and_then(|s| s.parse::<CanonicalDeclineCode>().ok())
        .unwrap_or(CanonicalDeclineCode::Unknown)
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
