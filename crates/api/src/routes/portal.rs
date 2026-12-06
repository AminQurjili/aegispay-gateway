//! Merchant Portal endpoints (`/v1/portal/*`), strictly tenant-scoped via [`RequireMerchantRole`].

use std::collections::BTreeMap;
use std::str::FromStr;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use domain::ids::{ApiKeyId, PaymentIntentId, WebhookEndpointId};
use domain::intent::{CaptureMethod, PaymentIntentStatus};
use domain::money::{Currency, PositiveMinorUnits};
use domain::secrets::Redacted;
use rand::{TryRng, rngs::SysRng};
use routing::{CaptureIntentInput, CreateIntentInput, CreateRefundInput, VoidIntentInput};
use storage::audit::{AuditEntry, append_audit_log};
use storage::auth::{
    NewApiKey, create_api_key, list_api_keys_for_merchant, revoke_api_key, sha256_bytes,
};
use storage::merchants::{UpdateMerchantConfig, get_merchant, update_merchant_config};
use storage::payments::{PaymentIntentFilter, list_intents_filtered, load_intent_for_merchant};
use storage::webhooks::{
    list_deliveries_for_merchant, list_endpoints_for_merchant, toggle_endpoint,
};
use time::format_description::well_known::Rfc3339;

use crate::AppState;
use crate::auth::RequireMerchantRole;
use crate::dto::{
    ApiKeyDto, CapturePaymentIntentRequest, CreateApiKeyRequest, CreatePaymentIntentResponse,
    CreateRefundRequest, CreateWebhookEndpointRequest, CreatedApiKeyResponse,
    CreatedWebhookEndpointResponse, DeclineBreakdownDto, MerchantBalanceDto,
    MerchantLedgerEntryDto, MerchantSettingsDto, PaginationQuery, PaymentIntentDto,
    PaymentIntentListQuery, PaymentIntentListResponse, PortalOverviewResponse, RefundDto,
    RefundResponse, SandboxCheckoutRequest, TimeSeriesPointDto, ToggleWebhookEndpointRequest,
    UpdateMerchantSettingsRequest, VoidPaymentIntentRequest, WebhookDeliveryDto,
    WebhookEndpointDto, WebhookReplayResponse, compute_rate_pct,
};
use crate::errors::{ApiError, ApiJson};
use crate::idempotency::{OptionalApiJson, OptionalIdempotencyKeyHeader, execute_idempotent};
use crate::routes::payments::{
    create_webhook_endpoint_for_merchant, list_payment_intents_for_merchant,
    load_intent_dto_with_details, parse_uuid_param, replay_delivery_for_merchant,
};

fn generate_api_key_secret() -> Result<(String, String), ApiError> {
    let mut bytes = [0u8; 24];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| ApiError::internal("Cryptographic RNG unavailable"))?;
    let raw = format!("sk_test_{}", hex::encode(bytes));
    let prefix: String = raw.chars().take(16).collect();
    Ok((raw, prefix))
}

fn escape_csv_cell(raw: &str) -> String {
    let neutralized = if raw.starts_with('=')
        || raw.starts_with('+')
        || raw.starts_with('-')
        || raw.starts_with('@')
    {
        format!("'{raw}")
    } else {
        raw.to_owned()
    };
    let escaped = neutralized.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

/// `GET /v1/portal/overview` — Merchant Dashboard KPIs, time series, decline breakdown, and recent intents.
#[utoipa::path(
    get,
    path = "/v1/portal/overview",
    tag = "Merchant Portal",
    responses(
        (status = 200, description = "Merchant dashboard overview", body = PortalOverviewResponse),
        (status = 401, description = "Unauthenticated", body = crate::errors::ProblemDetails),
        (status = 403, description = "Merchant role required", body = crate::errors::ProblemDetails)
    )
)]
pub async fn overview(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
) -> Result<Json<PortalOverviewResponse>, ApiError> {
    let merchant = get_merchant(&state.pool, auth.merchant_id)
        .await?
        .ok_or_else(|| ApiError::not_found("MERCHANT_NOT_FOUND", "Merchant not found"))?;
    let primary_currency = merchant.default_currency.as_str().to_owned();

    let intents = list_intents_filtered(
        &state.pool,
        &PaymentIntentFilter {
            merchant_id: Some(auth.merchant_id),
            limit: 200,
            offset: 0,
            ..Default::default()
        },
    )
    .await?;

    let raw_balances = ledger::get_merchant_balances(&state.pool, auth.merchant_id).await?;
    let balances: Vec<MerchantBalanceDto> = raw_balances.into_iter().map(Into::into).collect();

    let mut net_available_minor: i64 = 0;
    let mut pending_auths_minor: i64 = 0;
    for bal in &balances {
        if bal.currency == primary_currency {
            net_available_minor = net_available_minor.saturating_add(bal.available_minor);
            pending_auths_minor = pending_auths_minor.saturating_add(bal.pending_minor);
        }
    }

    let mut gross_volume_minor: i64 = 0;
    let mut approved_count: u64 = 0;
    let mut declined_count: u64 = 0;
    let mut pending_recon_count: u64 = 0;

    #[derive(Default)]
    struct DayAgg {
        volume: i64,
        approved: u64,
        declined: u64,
    }
    let mut series_map: BTreeMap<String, DayAgg> = BTreeMap::new();
    let mut decline_map: BTreeMap<String, u64> = BTreeMap::new();

    for row in &intents {
        let day_bucket = row.created_at.date().to_string();
        let entry = series_map.entry(day_bucket).or_default();

        match row.status {
            PaymentIntentStatus::Authorized
            | PaymentIntentStatus::Captured
            | PaymentIntentStatus::PartiallyCaptured
            | PaymentIntentStatus::PartiallyRefunded
            | PaymentIntentStatus::Refunded => {
                approved_count = approved_count.saturating_add(1);
                entry.approved = entry.approved.saturating_add(1);
                if row.currency == merchant.default_currency {
                    let amt = if row.captured_minor > 0 {
                        row.captured_minor
                    } else {
                        row.authorized_minor
                    };
                    gross_volume_minor = gross_volume_minor.saturating_add(amt);
                    entry.volume = entry.volume.saturating_add(amt);
                }
            }
            PaymentIntentStatus::Failed => {
                declined_count = declined_count.saturating_add(1);
                entry.declined = entry.declined.saturating_add(1);
                let code = row
                    .failure_code
                    .map_or_else(|| "UNKNOWN".to_owned(), |c| c.as_str().to_owned());
                let count = decline_map.entry(code).or_insert(0);
                *count = count.saturating_add(1);
            }
            PaymentIntentStatus::UnknownPendingRecon => {
                pending_recon_count = pending_recon_count.saturating_add(1);
            }
            PaymentIntentStatus::Created
            | PaymentIntentStatus::RequiresAction
            | PaymentIntentStatus::Authorizing
            | PaymentIntentStatus::Voided => {}
        }
    }

    let auth_rate_pct = compute_rate_pct(
        approved_count,
        approved_count.saturating_add(declined_count),
    );

    let time_series = series_map
        .into_iter()
        .map(|(bucket, agg)| TimeSeriesPointDto {
            bucket,
            gross_volume_minor: agg.volume,
            auth_rate_pct: compute_rate_pct(
                agg.approved,
                agg.approved.saturating_add(agg.declined),
            ),
            approved_count: agg.approved,
            declined_count: agg.declined,
        })
        .collect();

    let decline_reasons = decline_map
        .into_iter()
        .map(|(code, count)| DeclineBreakdownDto { code, count })
        .collect();

    let total_intents = u64::try_from(intents.len()).unwrap_or(0);
    let recent_payments = intents.into_iter().take(10).map(Into::into).collect();

    Ok(Json(PortalOverviewResponse {
        currency: primary_currency,
        gross_volume_minor,
        auth_rate_pct,
        net_available_minor,
        pending_auths_minor,
        total_intents,
        approved_count,
        declined_count,
        pending_recon_count,
        balances,
        time_series,
        decline_reasons,
        recent_payments,
    }))
}

/// `GET /v1/portal/payments` — paginated payment intents for the portal merchant.
pub async fn list_payments(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Query(query): Query<PaymentIntentListQuery>,
) -> Result<Json<PaymentIntentListResponse>, ApiError> {
    list_payment_intents_for_merchant(&state, auth.merchant_id, query).await
}

/// `GET /v1/portal/payments/{id}` — intent details with attempts, refunds, and linked ledger entries.
pub async fn get_payment(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Path(raw_id): Path<String>,
) -> Result<Json<PaymentIntentDto>, ApiError> {
    let intent_id = PaymentIntentId::from_uuid(parse_uuid_param(&raw_id, "id")?);
    let row = load_intent_for_merchant(&state.pool, intent_id, auth.merchant_id)
        .await?
        .ok_or_else(|| {
            ApiError::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found")
        })?;

    let mut dto = load_intent_dto_with_details(&state, row).await?;
    let all_entries = ledger::list_merchant_entries(&state.pool, auth.merchant_id, 200, 0).await?;
    let linked_entries: Vec<MerchantLedgerEntryDto> = all_entries
        .into_iter()
        .filter(|e| e.payment_intent_id == Some(intent_id))
        .map(Into::into)
        .collect();
    dto.ledger_entries = Some(linked_entries);
    Ok(Json(dto))
}

/// `POST /v1/portal/payments/{id}/capture` — captures an authorized payment from the Merchant Portal.
pub async fn capture_payment(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Path(raw_id): Path<String>,
    idem: OptionalIdempotencyKeyHeader,
    OptionalApiJson {
        value: req,
        raw_bytes,
    }: OptionalApiJson<CapturePaymentIntentRequest>,
) -> Result<Response, ApiError> {
    let intent_uuid = parse_uuid_param(&raw_id, "id")?;
    let intent_id = PaymentIntentId::from_uuid(intent_uuid);
    let amount = req.amount_minor.map(PositiveMinorUnits::new).transpose()?;
    let endpoint = format!("POST:/v1/portal/payments/{intent_uuid}/capture");

    let run = || async {
        let updated = state
            .payment_service
            .capture_intent(CaptureIntentInput {
                merchant_id: Some(auth.merchant_id),
                payment_intent_id: intent_id,
                amount,
                idempotency_key: idem.0.clone(),
            })
            .await?;
        let dto = load_intent_dto_with_details(&state, updated).await?;
        let val = serde_json::to_value(&dto)
            .map_err(|_| ApiError::internal("Failed to serialize capture response"))?;
        Ok((StatusCode::OK, val))
    };

    if let Some(ref key) = idem.0 {
        execute_idempotent(
            &state.pool,
            auth.merchant_id,
            &endpoint,
            key,
            &raw_bytes,
            run,
        )
        .await
    } else {
        let (status, val) = run().await?;
        Ok((status, Json(val)).into_response())
    }
}

/// `POST /v1/portal/payments/{id}/void` — voids an authorized or created payment from the Merchant Portal.
pub async fn void_payment(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Path(raw_id): Path<String>,
    idem: OptionalIdempotencyKeyHeader,
    OptionalApiJson {
        value: _req,
        raw_bytes,
    }: OptionalApiJson<VoidPaymentIntentRequest>,
) -> Result<Response, ApiError> {
    let intent_uuid = parse_uuid_param(&raw_id, "id")?;
    let intent_id = PaymentIntentId::from_uuid(intent_uuid);
    let endpoint = format!("POST:/v1/portal/payments/{intent_uuid}/void");

    let run = || async {
        let updated = state
            .payment_service
            .void_intent(VoidIntentInput {
                merchant_id: Some(auth.merchant_id),
                payment_intent_id: intent_id,
                idempotency_key: idem.0.clone(),
            })
            .await?;
        let dto = load_intent_dto_with_details(&state, updated).await?;
        let val = serde_json::to_value(&dto)
            .map_err(|_| ApiError::internal("Failed to serialize void response"))?;
        Ok((StatusCode::OK, val))
    };

    if let Some(ref key) = idem.0 {
        execute_idempotent(
            &state.pool,
            auth.merchant_id,
            &endpoint,
            key,
            &raw_bytes,
            run,
        )
        .await
    } else {
        let (status, val) = run().await?;
        Ok((status, Json(val)).into_response())
    }
}

/// `POST /v1/portal/refunds` — creates a full or partial refund from the Merchant Portal.
pub async fn create_refund(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    idem: OptionalIdempotencyKeyHeader,
    ApiJson {
        value: req,
        raw_bytes,
    }: ApiJson<CreateRefundRequest>,
) -> Result<Response, ApiError> {
    let amount = req.amount_minor.map(PositiveMinorUnits::new).transpose()?;
    let intent_id = PaymentIntentId::from_uuid(req.payment_intent_id);

    let run = || async {
        let result = state
            .payment_service
            .create_refund(CreateRefundInput {
                merchant_id: Some(auth.merchant_id),
                payment_intent_id: intent_id,
                amount,
                reason: req.reason,
                idempotency_key: idem.0.clone(),
            })
            .await?;
        let resp = RefundResponse {
            refund: RefundDto::from(result.refund),
            intent: PaymentIntentDto::from(result.intent),
        };
        let val = serde_json::to_value(&resp)
            .map_err(|_| ApiError::internal("Failed to serialize refund response"))?;
        Ok((StatusCode::CREATED, val))
    };

    if let Some(ref key) = idem.0 {
        execute_idempotent(
            &state.pool,
            auth.merchant_id,
            "POST:/v1/portal/refunds",
            key,
            &raw_bytes,
            run,
        )
        .await
    } else {
        let (status, val) = run().await?;
        Ok((status, Json(val)).into_response())
    }
}

/// `GET /v1/portal/balances` — returns merchant balances by currency.
pub async fn get_balances(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
) -> Result<Json<Vec<MerchantBalanceDto>>, ApiError> {
    let balances = ledger::get_merchant_balances(&state.pool, auth.merchant_id).await?;
    Ok(Json(balances.into_iter().map(Into::into).collect()))
}

/// `GET /v1/portal/ledger/entries` — returns paginated ledger entries for the portal merchant.
pub async fn get_ledger_entries(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<Vec<MerchantLedgerEntryDto>>, ApiError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let rows = ledger::list_merchant_entries(&state.pool, auth.merchant_id, limit, offset).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `GET /v1/portal/ledger/export.csv` — exports merchant ledger entries as RFC 4180 CSV.
pub async fn export_ledger_csv(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
) -> Result<Response, ApiError> {
    let rows = ledger::list_merchant_entries(&state.pool, auth.merchant_id, 200, 0).await?;
    let mut csv = String::from(
        "entry_id,journal_id,payment_intent_id,event_type,journal_status,account_code,direction,amount_minor,currency,description,created_at\n",
    );

    for r in rows {
        let dto = MerchantLedgerEntryDto::from(r);
        let intent_str = dto
            .payment_intent_id
            .map_or_else(String::new, |id| id.to_string());
        let created_str = dto.created_at.format(&Rfc3339).unwrap_or_default();
        let line = format!(
            "{},{},{},{},{},{},{},{},{},{},{}\n",
            escape_csv_cell(&dto.entry_id.to_string()),
            escape_csv_cell(&dto.journal_id.to_string()),
            escape_csv_cell(&intent_str),
            escape_csv_cell(&dto.event_type),
            escape_csv_cell(&dto.journal_status),
            escape_csv_cell(&dto.account_code),
            escape_csv_cell(&dto.direction),
            dto.amount_minor,
            escape_csv_cell(&dto.currency),
            escape_csv_cell(&dto.description),
            escape_csv_cell(&created_str),
        );
        csv.push_str(&line);
    }

    let mut resp = (StatusCode::OK, csv).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"aegispay-ledger.csv\""),
    );
    Ok(resp)
}

/// `GET /v1/portal/api-keys` — lists masked API keys for the merchant.
pub async fn list_api_keys(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
) -> Result<Json<Vec<ApiKeyDto>>, ApiError> {
    let rows = list_api_keys_for_merchant(&state.pool, auth.merchant_id).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `POST /v1/portal/api-keys` — generates a new API key and returns the raw `sk_test_...` secret ONCE.
pub async fn create_portal_api_key(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    ApiJson { value: req, .. }: ApiJson<CreateApiKeyRequest>,
) -> Result<(StatusCode, Json<CreatedApiKeyResponse>), ApiError> {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::unprocessable(
            "INVALID_API_KEY_NAME",
            "API key name must be between 1 and 100 characters",
        ));
    }

    let scopes = req
        .scopes
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| vec!["payments:read".to_owned(), "payments:write".to_owned()]);
    let (raw_secret, prefix) = generate_api_key_secret()?;
    let hash = sha256_bytes(raw_secret.as_bytes());

    let mut tx = state.pool.begin().await.map_err(|err| {
        tracing::error!(error = %err, "failed to begin api key creation tx");
        ApiError::internal("Failed to create API key")
    })?;

    let row = create_api_key(
        &mut *tx,
        &NewApiKey {
            id: None,
            merchant_id: auth.merchant_id,
            name: name.to_owned(),
            key_prefix: prefix,
            key_hash: Redacted::new(hash.to_vec()),
            scopes,
        },
    )
    .await?;

    append_audit_log(
        &mut *tx,
        &AuditEntry {
            actor_user_id: Some(auth.user.user_id),
            actor_role: auth.user.role.as_str().to_owned(),
            actor_ip: Some(auth.user.actor_ip.clone()),
            actor_user_agent: auth.user.actor_user_agent.clone(),
            action: "api_key.created".to_owned(),
            resource_type: "api_key".to_owned(),
            resource_id: Some(row.id.to_string()),
            diff: serde_json::json!({
                "merchant_id": auth.merchant_id,
                "name": row.name,
                "key_prefix": row.key_prefix,
            }),
        },
    )
    .await?;

    tx.commit().await.map_err(|err| {
        tracing::error!(error = %err, "failed to commit api key creation tx");
        ApiError::internal("Failed to create API key")
    })?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedApiKeyResponse {
            key: ApiKeyDto::from(row),
            plaintext_secret: raw_secret,
        }),
    ))
}

/// `DELETE /v1/portal/api-keys/{id}` — revokes a merchant API key.
pub async fn delete_portal_api_key(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Path(raw_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let key_id = ApiKeyId::from_uuid(parse_uuid_param(&raw_id, "id")?);
    let mut tx = state.pool.begin().await.map_err(|err| {
        tracing::error!(error = %err, "failed to begin api key revocation tx");
        ApiError::internal("Failed to revoke API key")
    })?;

    revoke_api_key(&mut *tx, auth.merchant_id, key_id).await?;
    append_audit_log(
        &mut *tx,
        &AuditEntry {
            actor_user_id: Some(auth.user.user_id),
            actor_role: auth.user.role.as_str().to_owned(),
            actor_ip: Some(auth.user.actor_ip.clone()),
            actor_user_agent: auth.user.actor_user_agent.clone(),
            action: "api_key.revoked".to_owned(),
            resource_type: "api_key".to_owned(),
            resource_id: Some(key_id.to_string()),
            diff: serde_json::json!({ "merchant_id": auth.merchant_id }),
        },
    )
    .await?;

    tx.commit().await.map_err(|err| {
        tracing::error!(error = %err, "failed to commit api key revocation tx");
        ApiError::internal("Failed to revoke API key")
    })?;

    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/portal/webhooks/endpoints` — lists merchant webhook endpoints.
pub async fn list_webhooks(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
) -> Result<Json<Vec<WebhookEndpointDto>>, ApiError> {
    let rows = list_endpoints_for_merchant(&state.pool, auth.merchant_id).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `POST /v1/portal/webhooks/endpoints` — creates a webhook endpoint for the portal merchant.
pub async fn create_webhook(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    ApiJson { value: req, .. }: ApiJson<CreateWebhookEndpointRequest>,
) -> Result<(StatusCode, Json<CreatedWebhookEndpointResponse>), ApiError> {
    create_webhook_endpoint_for_merchant(&state, auth.merchant_id, req).await
}

/// `PATCH /v1/portal/webhooks/endpoints/{id}` — toggles `is_active` on a merchant webhook endpoint.
pub async fn patch_webhook(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Path(raw_id): Path<String>,
    ApiJson { value: req, .. }: ApiJson<ToggleWebhookEndpointRequest>,
) -> Result<Json<WebhookEndpointDto>, ApiError> {
    let endpoint_id = WebhookEndpointId::from_uuid(parse_uuid_param(&raw_id, "id")?);
    let updated =
        toggle_endpoint(&state.pool, auth.merchant_id, endpoint_id, req.is_active).await?;
    Ok(Json(WebhookEndpointDto::from(updated)))
}

/// `GET /v1/portal/webhooks/deliveries` — lists recent webhook delivery attempts.
pub async fn list_webhook_deliveries(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<Vec<WebhookDeliveryDto>>, ApiError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let rows = list_deliveries_for_merchant(&state.pool, auth.merchant_id, limit, offset).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `POST /v1/portal/webhooks/deliveries/{id}/replay` — manually requeues a webhook delivery.
pub async fn replay_webhook(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    Path(raw_id): Path<String>,
) -> Result<Json<WebhookReplayResponse>, ApiError> {
    replay_delivery_for_merchant(&state, auth.merchant_id, &raw_id).await
}

/// `GET /v1/portal/settings` — returns merchant profile and failover configuration.
pub async fn get_settings(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
) -> Result<Json<MerchantSettingsDto>, ApiError> {
    let merchant = get_merchant(&state.pool, auth.merchant_id)
        .await?
        .ok_or_else(|| ApiError::not_found("MERCHANT_NOT_FOUND", "Merchant not found"))?;
    Ok(Json(MerchantSettingsDto::from(merchant)))
}

/// `PATCH /v1/portal/settings` — updates `auto_failover_enabled` for the portal merchant.
pub async fn update_settings(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    ApiJson { value: req, .. }: ApiJson<UpdateMerchantSettingsRequest>,
) -> Result<Json<MerchantSettingsDto>, ApiError> {
    let mut tx = state.pool.begin().await.map_err(|err| {
        tracing::error!(error = %err, "failed to begin merchant settings tx");
        ApiError::internal("Failed to update merchant settings")
    })?;

    let updated = update_merchant_config(
        &mut *tx,
        auth.merchant_id,
        &UpdateMerchantConfig {
            auto_failover_enabled: Some(req.auto_failover_enabled),
            ..Default::default()
        },
    )
    .await?;

    append_audit_log(
        &mut *tx,
        &AuditEntry {
            actor_user_id: Some(auth.user.user_id),
            actor_role: auth.user.role.as_str().to_owned(),
            actor_ip: Some(auth.user.actor_ip.clone()),
            actor_user_agent: auth.user.actor_user_agent.clone(),
            action: "merchant.settings_updated".to_owned(),
            resource_type: "merchant".to_owned(),
            resource_id: Some(auth.merchant_id.to_string()),
            diff: serde_json::json!({
                "auto_failover_enabled": updated.auto_failover_enabled,
            }),
        },
    )
    .await?;

    tx.commit().await.map_err(|err| {
        tracing::error!(error = %err, "failed to commit merchant settings tx");
        ApiError::internal("Failed to update merchant settings")
    })?;

    Ok(Json(MerchantSettingsDto::from(updated)))
}

/// `POST /v1/portal/sandbox/checkout` — creates a test checkout PaymentIntent for the portal merchant.
pub async fn portal_sandbox_checkout(
    State(state): State<AppState>,
    auth: RequireMerchantRole,
    OptionalApiJson { value: req, .. }: OptionalApiJson<SandboxCheckoutRequest>,
) -> Result<(StatusCode, Json<CreatePaymentIntentResponse>), ApiError> {
    let amount_minor = req.amount_minor.unwrap_or(2_500);
    let amount = PositiveMinorUnits::new(amount_minor)?;
    let currency_raw = req.currency.as_deref().unwrap_or("USD");
    let currency = Currency::from_str(currency_raw.trim())?;
    let capture_raw = req
        .capture_method
        .as_deref()
        .or(req.capture_mode.as_deref())
        .unwrap_or("AUTOMATIC");
    let capture_method = CaptureMethod::from_str(capture_raw.trim())?;

    let created = state
        .payment_service
        .create_intent(CreateIntentInput {
            merchant_id: auth.merchant_id,
            amount,
            currency,
            capture_method,
            customer_email: req.customer_email,
            description: Some(
                req.description
                    .unwrap_or_else(|| "Portal Sandbox Test Payment".to_owned()),
            ),
            metadata: serde_json::json!({ "source": "portal_sandbox" }),
            expires_in_seconds: Some(3_600),
        })
        .await?;

    let checkout_url = format!(
        "/pay/{}?secret={}",
        created.intent.id,
        created.client_secret()
    );
    let secret = created.client_secret().to_owned();
    Ok((
        StatusCode::CREATED,
        Json(CreatePaymentIntentResponse {
            intent: PaymentIntentDto::from(created.intent),
            client_secret: secret,
            checkout_url,
        }),
    ))
}
