//! Internal Back Office Admin endpoints (`/v1/admin/*`).
//!
//! All read endpoints require [`RequireAdminRole`]; all mutating endpoints require
//! [`RequireAdminWriteRole`] and append an immutable `audit_logs` entry.

use std::collections::HashMap;
use std::str::FromStr;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use domain::connector::{CanonicalDeclineCode, InquiryOutcome, InquiryRequest};
use domain::ids::{LedgerJournalId, MerchantId, PaymentIntentId};
use domain::intent::{PaymentIntentStatus, ReconProofSource, ReconResolution, ReconciliationProof};
use domain::money::{Currency, PositiveMinorUnits};
use domain::secrets::Redacted;
use pop_simulator::FaultInjectionState;
use routing::CircuitState;
use storage::audit::{AuditEntry, AuditLogFilter, append_audit_log, list_audit_logs};
use storage::auth::{NewUser, UserRole, create_user};
use storage::merchants::{
    MerchantStatus, NewMerchant, UpdateMerchantConfig, create_merchant, get_merchant,
    list_merchants, update_merchant_config,
};
use storage::payments::{
    PaymentIntentFilter, list_attempts_for_intent, list_intents_filtered,
    list_unknown_pending_recon, load_intent_by_id,
};
use storage::pops::{UpdatePopConfig, list_all_pops, update_pop_config};
use time::OffsetDateTime;

use crate::AppState;
use crate::auth::{RequireAdminRole, RequireAdminWriteRole, hash_password};
use crate::dto::{
    AdminOverviewResponse, AuditLogDto, AuditLogListQuery, AuthUserDto, CreateMerchantRequest,
    CreateMerchantResponse, FaultInjectionRequest, JournalListQuery, LedgerJournalSummaryDto,
    LedgerJournalWithEntriesDto, MerchantSettingsDto, PaginationQuery, PaymentIntentDto,
    PopConnectorDto, ReconQueueItemDto, ResolveReconRequest, TrialBalanceCurrencyDto,
    TrialBalanceResponse, UpdateMerchantAdminRequest, UpdatePopConnectorRequest, compute_rate_pct,
};
use crate::errors::{ApiError, ApiJson};
use crate::routes::payments::{load_intent_dto_with_details, parse_uuid_param};

/// `GET /v1/admin/overview` — global GMV, auth rate, net margin, PoP health, recon count, and trial balance.
#[utoipa::path(
    get,
    path = "/v1/admin/overview",
    tag = "Back Office Admin",
    responses(
        (status = 200, description = "Admin command center overview", body = AdminOverviewResponse),
        (status = 401, description = "Unauthenticated", body = crate::errors::ProblemDetails),
        (status = 403, description = "Admin role required", body = crate::errors::ProblemDetails)
    )
)]
pub async fn overview(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
) -> Result<Json<AdminOverviewResponse>, ApiError> {
    let merchants = list_merchants(&state.pool, 200, 0).await?;
    let active_merchants = u64::try_from(
        merchants
            .iter()
            .filter(|m| m.status == MerchantStatus::Active)
            .count(),
    )
    .unwrap_or(0);

    let intents = list_intents_filtered(
        &state.pool,
        &PaymentIntentFilter {
            merchant_id: None,
            limit: 200,
            offset: 0,
            ..Default::default()
        },
    )
    .await?;

    let mut global_gmv_minor: i64 = 0;
    let mut approved: u64 = 0;
    let mut declined: u64 = 0;
    for intent in &intents {
        match intent.status {
            PaymentIntentStatus::Authorized
            | PaymentIntentStatus::Captured
            | PaymentIntentStatus::PartiallyCaptured
            | PaymentIntentStatus::PartiallyRefunded
            | PaymentIntentStatus::Refunded => {
                approved = approved.saturating_add(1);
                let amt = if intent.captured_minor > 0 {
                    intent.captured_minor
                } else {
                    intent.authorized_minor
                };
                global_gmv_minor = global_gmv_minor.saturating_add(amt);
            }
            PaymentIntentStatus::Failed => {
                declined = declined.saturating_add(1);
            }
            _ => {}
        }
    }
    let auth_rate_pct = compute_rate_pct(approved, approved.saturating_add(declined));

    let recon_items = list_unknown_pending_recon(&state.pool, 0, 200).await?;
    let open_recon_count = u64::try_from(recon_items.len()).unwrap_or(0);

    let trial_rows = ledger::verify_global_trial_balance(&state.pool).await?;
    let trial_balance_balanced = trial_rows.iter().all(|r| r.is_balanced);
    let trial_balance: Vec<TrialBalanceCurrencyDto> =
        trial_rows.into_iter().map(Into::into).collect();

    let groups = ledger::list_account_group_balances(&state.pool, None).await?;
    let mut fee_revenue_minor: i64 = 0;
    let mut pop_cost_minor: i64 = 0;
    for grp in groups {
        if grp.account_group.starts_with("SYS:FEE_REVENUE:") {
            fee_revenue_minor = fee_revenue_minor.saturating_add(grp.posted_minor);
        } else if grp.account_group.starts_with("SYS:POP_COST:") {
            pop_cost_minor = pop_cost_minor.saturating_add(grp.posted_minor);
        }
    }
    let net_margin_minor = fee_revenue_minor.saturating_sub(pop_cost_minor);

    let pop_configs = list_all_pops(&state.pool).await?;
    let mut connectors = Vec::with_capacity(pop_configs.len());
    let mut open_circuit_breakers: u64 = 0;
    for cfg in pop_configs {
        let cb = state.circuit_breakers.status(&cfg.provider_id).await;
        if cb.state == CircuitState::Open {
            open_circuit_breakers = open_circuit_breakers.saturating_add(1);
        }
        connectors.push(PopConnectorDto::from_parts(cfg, cb));
    }

    Ok(Json(AdminOverviewResponse {
        global_gmv_minor,
        auth_rate_pct,
        net_margin_minor,
        active_merchants,
        open_recon_count,
        open_circuit_breakers,
        trial_balance_balanced,
        trial_balance,
        connectors,
    }))
}

/// `GET /v1/admin/merchants` — lists all merchant tenants.
#[utoipa::path(
    get,
    path = "/v1/admin/merchants",
    tag = "Back Office Admin",
    params(PaginationQuery),
    responses(
        (status = 200, description = "List of merchants", body = Vec<MerchantSettingsDto>),
        (status = 403, description = "Admin role required", body = crate::errors::ProblemDetails)
    )
)]
pub async fn list_admin_merchants(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<Vec<MerchantSettingsDto>>, ApiError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let rows = list_merchants(&state.pool, limit, offset).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `POST /v1/admin/merchants` — provisions a new merchant, initial `MERCHANT_OWNER` user, default ledger accounts, and audit log.
#[utoipa::path(
    post,
    path = "/v1/admin/merchants",
    tag = "Back Office Admin",
    request_body = CreateMerchantRequest,
    responses(
        (status = 201, description = "Merchant created", body = CreateMerchantResponse),
        (status = 403, description = "Admin write role required", body = crate::errors::ProblemDetails),
        (status = 409, description = "Duplicate merchant slug or email", body = crate::errors::ProblemDetails),
        (status = 422, description = "Validation error", body = crate::errors::ProblemDetails)
    )
)]
pub async fn create_admin_merchant(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    ApiJson { value: req, .. }: ApiJson<CreateMerchantRequest>,
) -> Result<(StatusCode, Json<CreateMerchantResponse>), ApiError> {
    let name = req.name.trim();
    let slug = req.slug.trim();
    let owner_email = req.owner_email.trim();
    if name.is_empty() || slug.is_empty() || owner_email.is_empty() {
        return Err(ApiError::unprocessable(
            "VALIDATION_ERROR",
            "name, slug, and owner_email must be non-empty",
        ));
    }

    let fee_bps = req.fee_bps.unwrap_or(250);
    let fee_fixed_minor = req.fee_fixed_minor.unwrap_or(30);
    if fee_bps < 0 || fee_fixed_minor < 0 {
        return Err(ApiError::unprocessable(
            "INVALID_FEE_CONFIG",
            "fee_bps and fee_fixed_minor must be non-negative",
        ));
    }

    let default_currency =
        Currency::from_str(req.default_currency.as_deref().unwrap_or("USD").trim())?;
    let auto_failover_enabled = req.auto_failover_enabled.unwrap_or(true);
    let password_hash = hash_password(&req.owner_password)?;

    let mut tx = state.pool.begin().await.map_err(|err| {
        tracing::error!(error = %err, "failed to begin admin create merchant tx");
        ApiError::internal("Failed to create merchant")
    })?;

    let merchant = create_merchant(
        &mut *tx,
        &NewMerchant {
            id: None,
            name: name.to_owned(),
            slug: slug.to_owned(),
            status: MerchantStatus::Active,
            default_currency,
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled,
        },
    )
    .await?;

    let owner = create_user(
        &mut *tx,
        &NewUser {
            id: None,
            merchant_id: Some(merchant.id),
            email: owner_email.to_owned(),
            password_hash: Redacted::new(password_hash),
            role: UserRole::MerchantOwner,
            is_active: true,
        },
    )
    .await?;

    ledger::ensure_merchant_accounts(&mut tx, merchant.id, default_currency).await?;

    append_audit_log(
        &mut *tx,
        &AuditEntry {
            actor_user_id: Some(auth.0.user_id),
            actor_role: auth.0.role.as_str().to_owned(),
            actor_ip: Some(auth.0.actor_ip.clone()),
            actor_user_agent: auth.0.actor_user_agent.clone(),
            action: "merchant.created".to_owned(),
            resource_type: "merchant".to_owned(),
            resource_id: Some(merchant.id.to_string()),
            diff: serde_json::json!({
                "name": merchant.name,
                "slug": merchant.slug,
                "default_currency": merchant.default_currency.as_str(),
                "fee_bps": merchant.fee_bps,
                "fee_fixed_minor": merchant.fee_fixed_minor,
                "owner_user_id": owner.id,
                "owner_email": owner.email,
            }),
        },
    )
    .await?;

    tx.commit().await.map_err(|err| {
        tracing::error!(error = %err, "failed to commit admin create merchant tx");
        ApiError::internal("Failed to create merchant")
    })?;

    let owner_uuid = owner.id.into_uuid();
    Ok((
        StatusCode::CREATED,
        Json(CreateMerchantResponse {
            merchant: MerchantSettingsDto::from(merchant.clone()),
            owner_user: AuthUserDto {
                user_id: owner_uuid,
                id: owner_uuid,
                email: owner.email,
                role: owner.role.as_str().to_owned(),
                merchant_id: Some(merchant.id.into_uuid()),
                merchant_name: Some(merchant.name),
            },
        }),
    ))
}

/// `PATCH /v1/admin/merchants/{id}` — updates merchant pricing, status, or failover config with audit log.
#[utoipa::path(
    patch,
    path = "/v1/admin/merchants/{id}",
    tag = "Back Office Admin",
    params(("id" = uuid::Uuid, Path, description = "Merchant ID")),
    request_body = UpdateMerchantAdminRequest,
    responses(
        (status = 200, description = "Merchant updated", body = MerchantSettingsDto),
        (status = 403, description = "Admin write role required", body = crate::errors::ProblemDetails),
        (status = 404, description = "Merchant not found", body = crate::errors::ProblemDetails),
        (status = 422, description = "Validation error", body = crate::errors::ProblemDetails)
    )
)]
pub async fn update_admin_merchant(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    Path(raw_id): Path<String>,
    ApiJson { value: req, .. }: ApiJson<UpdateMerchantAdminRequest>,
) -> Result<Json<MerchantSettingsDto>, ApiError> {
    let merchant_id = MerchantId::from_uuid(parse_uuid_param(&raw_id, "id")?);
    if let Some(bps) = req.fee_bps
        && bps < 0
    {
        return Err(ApiError::unprocessable(
            "INVALID_FEE_CONFIG",
            "fee_bps must be non-negative",
        ));
    }
    if let Some(fixed) = req.fee_fixed_minor
        && fixed < 0
    {
        return Err(ApiError::unprocessable(
            "INVALID_FEE_CONFIG",
            "fee_fixed_minor must be non-negative",
        ));
    }

    let status = req
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(MerchantStatus::from_str)
        .transpose()?;

    let mut tx = state.pool.begin().await.map_err(|err| {
        tracing::error!(error = %err, "failed to begin admin update merchant tx");
        ApiError::internal("Failed to update merchant")
    })?;

    let before = get_merchant(&mut *tx, merchant_id)
        .await?
        .ok_or_else(|| ApiError::not_found("MERCHANT_NOT_FOUND", "Merchant not found"))?;

    let after = update_merchant_config(
        &mut *tx,
        merchant_id,
        &UpdateMerchantConfig {
            fee_bps: req.fee_bps,
            fee_fixed_minor: req.fee_fixed_minor,
            status,
            auto_failover_enabled: req.auto_failover_enabled,
        },
    )
    .await?;

    append_audit_log(
        &mut *tx,
        &AuditEntry {
            actor_user_id: Some(auth.0.user_id),
            actor_role: auth.0.role.as_str().to_owned(),
            actor_ip: Some(auth.0.actor_ip.clone()),
            actor_user_agent: auth.0.actor_user_agent.clone(),
            action: "merchant.updated".to_owned(),
            resource_type: "merchant".to_owned(),
            resource_id: Some(merchant_id.to_string()),
            diff: serde_json::json!({
                "before": {
                    "status": before.status.as_str(),
                    "fee_bps": before.fee_bps,
                    "fee_fixed_minor": before.fee_fixed_minor,
                    "auto_failover_enabled": before.auto_failover_enabled,
                },
                "after": {
                    "status": after.status.as_str(),
                    "fee_bps": after.fee_bps,
                    "fee_fixed_minor": after.fee_fixed_minor,
                    "auto_failover_enabled": after.auto_failover_enabled,
                },
            }),
        },
    )
    .await?;

    tx.commit().await.map_err(|err| {
        tracing::error!(error = %err, "failed to commit admin update merchant tx");
        ApiError::internal("Failed to update merchant")
    })?;

    Ok(Json(MerchantSettingsDto::from(after)))
}

/// `GET /v1/admin/connectors` — lists all PoP routing configurations paired with live Valkey circuit breakers.
pub async fn list_connectors(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
) -> Result<Json<Vec<PopConnectorDto>>, ApiError> {
    let configs = list_all_pops(&state.pool).await?;
    let mut out = Vec::with_capacity(configs.len());
    for cfg in configs {
        let cb = state.circuit_breakers.status(&cfg.provider_id).await;
        out.push(PopConnectorDto::from_parts(cfg, cb));
    }
    Ok(Json(out))
}

/// `PATCH /v1/admin/connectors/{provider_id}` — updates PoP routing priority, cost, or enabled toggle + audit log.
pub async fn update_connector(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    Path(provider_id): Path<String>,
    ApiJson { value: req, .. }: ApiJson<UpdatePopConnectorRequest>,
) -> Result<Json<PopConnectorDto>, ApiError> {
    if let Some(p) = req.priority
        && p <= 0
    {
        return Err(ApiError::unprocessable(
            "INVALID_PRIORITY",
            "Connector priority must be > 0",
        ));
    }
    if let Some(bps) = req.cost_bps
        && bps < 0
    {
        return Err(ApiError::unprocessable(
            "INVALID_COST",
            "Connector cost_bps must be >= 0",
        ));
    }
    if let Some(fixed) = req.cost_fixed_minor
        && fixed < 0
    {
        return Err(ApiError::unprocessable(
            "INVALID_COST",
            "Connector cost_fixed_minor must be >= 0",
        ));
    }
    if let Some(ref currencies) = req.supported_currencies {
        for c in currencies {
            Currency::from_str(c.trim())?;
        }
    }

    let mut tx = state.pool.begin().await.map_err(|err| {
        tracing::error!(error = %err, "failed to begin update connector tx");
        ApiError::internal("Failed to update connector")
    })?;

    let updated = update_pop_config(
        &mut *tx,
        provider_id.trim(),
        &UpdatePopConfig {
            priority: req.priority,
            enabled: req.enabled,
            cost_bps: req.cost_bps,
            cost_fixed_minor: req.cost_fixed_minor,
            supported_currencies: req.supported_currencies,
        },
    )
    .await?;

    append_audit_log(
        &mut *tx,
        &AuditEntry {
            actor_user_id: Some(auth.0.user_id),
            actor_role: auth.0.role.as_str().to_owned(),
            actor_ip: Some(auth.0.actor_ip.clone()),
            actor_user_agent: auth.0.actor_user_agent.clone(),
            action: "connector.config_updated".to_owned(),
            resource_type: "pop_config".to_owned(),
            resource_id: Some(updated.provider_id.clone()),
            diff: serde_json::json!({
                "priority": updated.priority,
                "enabled": updated.enabled,
                "cost_bps": updated.cost_bps,
                "cost_fixed_minor": updated.cost_fixed_minor,
                "supported_currencies": updated.supported_currencies,
            }),
        },
    )
    .await?;

    tx.commit().await.map_err(|err| {
        tracing::error!(error = %err, "failed to commit update connector tx");
        ApiError::internal("Failed to update connector")
    })?;

    let cb = state.circuit_breakers.status(&updated.provider_id).await;
    Ok(Json(PopConnectorDto::from_parts(updated, cb)))
}

/// `POST /v1/admin/connectors/{provider_id}/circuit-breaker/reset` — resets a PoP circuit breaker + audit log.
pub async fn reset_connector_circuit_breaker(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    Path(provider_id): Path<String>,
) -> Result<Json<PopConnectorDto>, ApiError> {
    let trimmed = provider_id.trim();
    let cfg = list_all_pops(&state.pool)
        .await?
        .into_iter()
        .find(|p| p.provider_id == trimmed)
        .ok_or_else(|| ApiError::not_found("CONNECTOR_NOT_FOUND", "PoP connector not found"))?;

    let cb = state.circuit_breakers.reset(&cfg.provider_id).await;
    append_audit_log(
        &state.pool,
        &AuditEntry {
            actor_user_id: Some(auth.0.user_id),
            actor_role: auth.0.role.as_str().to_owned(),
            actor_ip: Some(auth.0.actor_ip.clone()),
            actor_user_agent: auth.0.actor_user_agent.clone(),
            action: "connector.circuit_breaker_reset".to_owned(),
            resource_type: "pop_config".to_owned(),
            resource_id: Some(cfg.provider_id.clone()),
            diff: serde_json::json!({
                "circuit_state": format!("{:?}", cb.state).to_uppercase(),
            }),
        },
    )
    .await?;

    Ok(Json(PopConnectorDto::from_parts(cfg, cb)))
}

/// `POST /v1/admin/connectors/fault-injection` — proxies fault injection to `pop-simulator` + audit log.
pub async fn set_fault_injection(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    ApiJson { value: req, .. }: ApiJson<FaultInjectionRequest>,
) -> Result<Json<FaultInjectionState>, ApiError> {
    let url = state
        .pop_sim_url
        .join("/sim/v1/admin/fault-injection")
        .map_err(|_| ApiError::internal("Invalid pop-simulator URL"))?;

    let resp = state
        .http_client
        .post(url)
        .json(&req)
        .send()
        .await
        .map_err(|_| {
            ApiError::bad_gateway(
                "POP_SIMULATOR_UNREACHABLE",
                "Failed to contact pop-simulator fault injection endpoint",
            )
        })?;

    if !resp.status().is_success() {
        return Err(ApiError::bad_gateway(
            "POP_SIMULATOR_ERROR",
            format!("pop-simulator returned HTTP {}", resp.status().as_u16()),
        ));
    }

    let sim_state = resp.json::<FaultInjectionState>().await.map_err(|_| {
        ApiError::bad_gateway(
            "POP_SIMULATOR_INVALID_RESPONSE",
            "Malformed fault-injection response from pop-simulator",
        )
    })?;

    append_audit_log(
        &state.pool,
        &AuditEntry {
            actor_user_id: Some(auth.0.user_id),
            actor_role: auth.0.role.as_str().to_owned(),
            actor_ip: Some(auth.0.actor_ip.clone()),
            actor_user_agent: auth.0.actor_user_agent.clone(),
            action: "connector.fault_injection_updated".to_owned(),
            resource_type: "pop_simulator".to_owned(),
            resource_id: Some(req.provider_id.clone()),
            diff: serde_json::json!({
                "provider_id": req.provider_id,
                "force_503": req.force_503,
            }),
        },
    )
    .await?;

    Ok(Json(sim_state))
}

/// `GET /v1/admin/ledger/trial-balance` — verifies global zero-sum trial balance across all currencies.
pub async fn get_trial_balance(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
) -> Result<Json<TrialBalanceResponse>, ApiError> {
    let currencies_raw = ledger::verify_global_trial_balance(&state.pool).await?;
    let is_balanced = currencies_raw.iter().all(|c| c.is_balanced);
    let groups_raw = ledger::list_account_group_balances(&state.pool, None).await?;

    Ok(Json(TrialBalanceResponse {
        is_balanced,
        currencies: currencies_raw.into_iter().map(Into::into).collect(),
        account_groups: groups_raw.into_iter().map(Into::into).collect(),
    }))
}

/// `GET /v1/admin/ledger/journals` — paginated list of double-entry ledger journals.
pub async fn list_admin_journals(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
    Query(query): Query<JournalListQuery>,
) -> Result<Json<Vec<LedgerJournalSummaryDto>>, ApiError> {
    let rows = ledger::list_journals(
        &state.pool,
        &ledger::JournalFilter {
            merchant_id: query.merchant_id.map(MerchantId::from_uuid),
            payment_intent_id: query.payment_intent_id.map(PaymentIntentId::from_uuid),
            event_type: query.event_type,
            status: None,
            limit: query.limit.unwrap_or(50).clamp(1, 200),
            offset: query.offset.unwrap_or(0).max(0),
        },
    )
    .await?;

    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `GET /v1/admin/ledger/journals/{id}` — inspects a single ledger journal and all its entries.
pub async fn get_admin_journal(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
    Path(raw_id): Path<String>,
) -> Result<Json<LedgerJournalWithEntriesDto>, ApiError> {
    let journal_id = LedgerJournalId::from_uuid(parse_uuid_param(&raw_id, "id")?);
    let journal = ledger::get_journal_with_entries(&state.pool, journal_id)
        .await?
        .ok_or_else(|| ApiError::not_found("JOURNAL_NOT_FOUND", "Ledger journal not found"))?;
    Ok(Json(LedgerJournalWithEntriesDto::from(journal)))
}

/// `GET /v1/admin/recon/queue` — lists `UNKNOWN_PENDING_RECON` payment intents awaiting resolution.
pub async fn list_recon_queue(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
) -> Result<Json<Vec<ReconQueueItemDto>>, ApiError> {
    let intents = list_unknown_pending_recon(&state.pool, 0, 200).await?;
    let merchants = list_merchants(&state.pool, 200, 0).await?;
    let merchant_names: HashMap<MerchantId, String> =
        merchants.into_iter().map(|m| (m.id, m.name)).collect();

    let now = OffsetDateTime::now_utc();
    let mut items = Vec::with_capacity(intents.len());
    for row in intents {
        let attempts = list_attempts_for_intent(&state.pool, row.id).await?;
        let age_seconds = (now - row.updated_at).whole_seconds().max(0);
        let merchant_name = merchant_names
            .get(&row.merchant_id)
            .cloned()
            .unwrap_or_else(|| row.merchant_id.to_string());
        items.push(ReconQueueItemDto {
            intent: PaymentIntentDto::from(row),
            merchant_name,
            age_seconds,
            attempts: attempts.into_iter().map(Into::into).collect(),
        });
    }

    Ok(Json(items))
}

/// `POST /v1/admin/recon/{intent_id}/inquire` — triggers upstream PoP inquiry and resolves if terminal.
pub async fn inquire_recon_intent(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    Path(raw_id): Path<String>,
) -> Result<Json<PaymentIntentDto>, ApiError> {
    let intent_id = PaymentIntentId::from_uuid(parse_uuid_param(&raw_id, "intent_id")?);
    let row = load_intent_by_id(&state.pool, intent_id)
        .await?
        .ok_or_else(|| {
            ApiError::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found")
        })?;

    if row.status != PaymentIntentStatus::UnknownPendingRecon {
        return Err(ApiError::conflict(
            "INVALID_INTENT_STATE",
            format!(
                "Payment intent is in status {}, expected UNKNOWN_PENDING_RECON",
                row.status
            ),
        ));
    }

    let attempts = list_attempts_for_intent(&state.pool, intent_id).await?;
    let attempt = attempts.last().ok_or_else(|| {
        ApiError::unprocessable(
            "NO_ATTEMPT_TO_INQUIRE",
            "Payment intent has no recorded upstream attempt to inquire",
        )
    })?;

    let connector = state.router.connector_for(&attempt.provider_id)?;
    let outcome = connector
        .inquiry(&InquiryRequest {
            payment_intent_id: intent_id,
            attempt_id: attempt.id,
            pop_reference: attempt.pop_reference.clone(),
        })
        .await
        .map_err(routing::PaymentServiceError::from)?;

    let resolution = match outcome {
        InquiryOutcome::StillPending => {
            append_audit_log(
                &state.pool,
                &AuditEntry {
                    actor_user_id: Some(auth.0.user_id),
                    actor_role: auth.0.role.as_str().to_owned(),
                    actor_ip: Some(auth.0.actor_ip.clone()),
                    actor_user_agent: auth.0.actor_user_agent.clone(),
                    action: "recon.inquiry_pending".to_owned(),
                    resource_type: "payment_intent".to_owned(),
                    resource_id: Some(intent_id.to_string()),
                    diff: serde_json::json!({
                        "provider_id": attempt.provider_id,
                        "attempt_id": attempt.id,
                        "outcome": "StillPending",
                    }),
                },
            )
            .await?;
            return Ok(Json(load_intent_dto_with_details(&state, row).await?));
        }
        InquiryOutcome::Authorized {
            pop_reference,
            auth_code,
        } => ReconResolution::Authorized {
            pop_reference,
            auth_code,
        },
        InquiryOutcome::Captured {
            pop_reference,
            auth_code,
            captured_amount,
        } => {
            let amount = match captured_amount {
                Some(amt) => amt,
                None => PositiveMinorUnits::new(row.amount_minor)?,
            };
            ReconResolution::Captured {
                pop_reference,
                auth_code,
                captured_amount: amount,
            }
        }
        InquiryOutcome::Voided { pop_reference } => ReconResolution::Voided { pop_reference },
        InquiryOutcome::Failed { code, message, .. } => ReconResolution::Failed {
            code,
            reason: message,
        },
    };

    let proof = ReconciliationProof::new(
        ReconProofSource::PopInquiry {
            provider_id: attempt.provider_id.clone(),
            attempt_id: attempt.id,
            pop_reference: attempt.pop_reference.clone(),
        },
        resolution,
        OffsetDateTime::now_utc(),
    );

    let updated = state
        .payment_service
        .resolve_unknown_intent(intent_id, &proof)
        .await?;

    append_audit_log(
        &state.pool,
        &AuditEntry {
            actor_user_id: Some(auth.0.user_id),
            actor_role: auth.0.role.as_str().to_owned(),
            actor_ip: Some(auth.0.actor_ip.clone()),
            actor_user_agent: auth.0.actor_user_agent.clone(),
            action: "recon.inquiry_resolved".to_owned(),
            resource_type: "payment_intent".to_owned(),
            resource_id: Some(intent_id.to_string()),
            diff: serde_json::json!({
                "provider_id": attempt.provider_id,
                "attempt_id": attempt.id,
                "new_status": updated.status.as_str(),
            }),
        },
    )
    .await?;

    Ok(Json(load_intent_dto_with_details(&state, updated).await?))
}

/// `POST /v1/admin/recon/{intent_id}/resolve` — manually resolves an `UNKNOWN_PENDING_RECON` intent with mandatory audit note.
pub async fn resolve_recon_intent(
    State(state): State<AppState>,
    auth: RequireAdminWriteRole,
    Path(raw_id): Path<String>,
    ApiJson { value: req, .. }: ApiJson<ResolveReconRequest>,
) -> Result<Json<PaymentIntentDto>, ApiError> {
    let intent_id = PaymentIntentId::from_uuid(parse_uuid_param(&raw_id, "intent_id")?);
    let reason = req.reason.trim();
    if reason.is_empty() {
        return Err(ApiError::unprocessable(
            "MISSING_RECON_REASON",
            "A non-empty reason note is required for manual reconciliation resolution",
        ));
    }

    let row = load_intent_by_id(&state.pool, intent_id)
        .await?
        .ok_or_else(|| {
            ApiError::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found")
        })?;

    let resolution_kind = req.resolution.trim().to_ascii_uppercase();
    let resolution = match resolution_kind.as_str() {
        "AUTHORIZED" => {
            let pop_reference = req
                .pop_reference
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("manual_auth_{intent_id}"), str::to_owned);
            ReconResolution::Authorized {
                pop_reference,
                auth_code: req.auth_code,
            }
        }
        "CAPTURED" => {
            let pop_reference = req
                .pop_reference
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("manual_cap_{intent_id}"), str::to_owned);
            let amt_minor = req.captured_amount_minor.unwrap_or(row.amount_minor);
            let captured_amount = PositiveMinorUnits::new(amt_minor)?;
            ReconResolution::Captured {
                pop_reference,
                auth_code: req.auth_code,
                captured_amount,
            }
        }
        "VOIDED" => {
            let pop_reference = req
                .pop_reference
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("manual_void_{intent_id}"), str::to_owned);
            ReconResolution::Voided { pop_reference }
        }
        "FAILED" => {
            let code = match req
                .decline_code
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => CanonicalDeclineCode::from_str(raw)?,
                None => CanonicalDeclineCode::ProcessingError,
            };
            ReconResolution::Failed {
                code,
                reason: reason.to_owned(),
            }
        }
        other => {
            return Err(ApiError::unprocessable(
                "INVALID_RECON_RESOLUTION",
                format!(
                    "Unsupported resolution '{other}'; expected AUTHORIZED, CAPTURED, VOIDED, or FAILED"
                ),
            ));
        }
    };

    let ticket_ref = req
        .ticket_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| "MANUAL_OPS".to_owned(), str::to_owned);

    let proof = ReconciliationProof::new(
        ReconProofSource::ManualOperator {
            operator_id: auth.0.user_id,
            ticket_ref,
            notes: reason.to_owned(),
        },
        resolution,
        OffsetDateTime::now_utc(),
    );

    let updated = state
        .payment_service
        .resolve_unknown_intent(intent_id, &proof)
        .await?;

    Ok(Json(load_intent_dto_with_details(&state, updated).await?))
}

/// `GET /v1/admin/audit-logs` — returns paginated immutable Back Office & security audit logs.
#[utoipa::path(
    get,
    path = "/v1/admin/audit-logs",
    tag = "Back Office Admin",
    params(AuditLogListQuery),
    responses(
        (status = 200, description = "Audit log stream", body = Vec<AuditLogDto>),
        (status = 403, description = "Admin role required", body = crate::errors::ProblemDetails)
    )
)]
pub async fn list_admin_audit_logs(
    State(state): State<AppState>,
    _auth: RequireAdminRole,
    Query(query): Query<AuditLogListQuery>,
) -> Result<Json<Vec<AuditLogDto>>, ApiError> {
    let rows = list_audit_logs(
        &state.pool,
        &AuditLogFilter {
            actor_user_id: None,
            action: query.action,
            resource_type: query.resource_type,
            resource_id: query.resource_id,
            limit: query.limit.unwrap_or(50).clamp(1, 200),
            offset: query.offset.unwrap_or(0).max(0),
        },
    )
    .await?;

    Ok(Json(rows.into_iter().map(Into::into).collect()))
}
