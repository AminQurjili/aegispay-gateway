//! Merchant M2M payment endpoints (`/v1/*`) and Hosted Checkout endpoints (`/v1/checkout/*`).

use std::str::FromStr;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use domain::ids::{MerchantId, PaymentIntentId, VaultTokenId};
use domain::intent::{CaptureMethod, CardBrand, CardSummary, PaymentIntentStatus};
use domain::money::{Currency, PositiveMinorUnits};
use domain::secrets::Redacted;
use rand::{TryRng, rngs::SysRng};
use routing::{
    CaptureIntentInput, ConfirmIntentInput, CreateIntentInput, CreateRefundInput, VoidIntentInput,
};
use storage::merchants::get_merchant;
use storage::outbox::requeue_for_manual_replay;
use storage::payments::{
    PaymentIntentFilter, PaymentIntentRow, list_attempts_for_intent, list_intents_filtered,
    list_refunds_for_intent, load_intent_by_id, load_intent_for_merchant,
};
use storage::webhooks::{
    NewWebhookEndpoint, create_endpoint, get_delivery_for_merchant, list_endpoints_for_merchant,
};
use url::Url;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{
    MerchantApiAuth, authenticate_api_key, extract_bearer_token, verify_checkout_secret,
};
use crate::dto::{
    CapturePaymentIntentRequest, CheckoutSecretQuery, ConfirmPaymentIntentRequest,
    ConfirmPaymentIntentResponse, CreatePaymentIntentRequest, CreatePaymentIntentResponse,
    CreateRefundRequest, CreateWebhookEndpointRequest, CreatedWebhookEndpointResponse,
    MerchantBalanceDto, MerchantLedgerEntryDto, PaginationQuery, PaymentIntentDto,
    PaymentIntentListQuery, PaymentIntentListResponse, PublicCheckoutIntentDto, RefundDto,
    RefundResponse, VoidPaymentIntentRequest, WebhookEndpointDto, WebhookReplayResponse,
};
use crate::errors::{ApiError, ApiJson};
use crate::idempotency::{
    IdempotencyKeyHeader, OptionalApiJson, OptionalIdempotencyKeyHeader, execute_idempotent,
};
use crate::middleware::{CHECKOUT_SECRET_HEADER, ClientIp};

/// Parses a UUID path parameter and returns a clean RFC 9457 error on malformed syntax.
pub fn parse_uuid_param(raw: &str, field: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw.trim()).map_err(|_| {
        ApiError::bad_request("INVALID_UUID", format!("Invalid UUID format for {field}"))
    })
}

/// Generates a CSPRNG `whsec_...` webhook signing secret.
pub fn generate_webhook_secret() -> Result<String, ApiError> {
    let mut bytes = [0u8; 24];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| ApiError::internal("Cryptographic RNG unavailable"))?;
    Ok(format!("whsec_{}", hex::encode(bytes)))
}

/// Validates and parses an optional `CardSummary` from confirmation request fields.
pub fn parse_confirm_card(
    req: &ConfirmPaymentIntentRequest,
) -> Result<Option<CardSummary>, ApiError> {
    let Some(token_raw) = req
        .token_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let token_id = VaultTokenId::parse(token_raw)?;

    let has_any_metadata = req.bin.is_some()
        || req.last4.is_some()
        || req.brand.is_some()
        || req.exp_month.is_some()
        || req.exp_year.is_some();

    if !has_any_metadata {
        let summary = CardSummary::new(token_id, "000000", "0000", CardBrand::Unknown, 12, 2030)?;
        return Ok(Some(summary));
    }

    let bin = req.bin.as_deref().unwrap_or("000000").trim();
    let last4 = req.last4.as_deref().unwrap_or("0000").trim();
    let brand_raw = req.brand.as_deref().unwrap_or("UNKNOWN").trim();
    let brand = CardBrand::from_str(brand_raw)?;
    let exp_month = req.exp_month.unwrap_or(12);
    let exp_year = req.exp_year.unwrap_or(2030);

    let summary = CardSummary::new(token_id, bin, last4, brand, exp_month, exp_year)?;
    Ok(Some(summary))
}

/// Builds a hydrated [`PaymentIntentDto`] including attempts and refunds.
pub async fn load_intent_dto_with_details(
    state: &AppState,
    row: PaymentIntentRow,
) -> Result<PaymentIntentDto, ApiError> {
    let attempts = list_attempts_for_intent(&state.pool, row.id).await?;
    let refunds = list_refunds_for_intent(&state.pool, row.id).await?;
    let mut dto = PaymentIntentDto::from(row);
    dto.attempts = Some(attempts.into_iter().map(Into::into).collect());
    dto.refunds = Some(refunds.into_iter().map(Into::into).collect());
    Ok(dto)
}

/// `POST /v1/payment_intents` — creates a new PaymentIntent (requires `Idempotency-Key`).
#[utoipa::path(
    post,
    path = "/v1/payment_intents",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Unique idempotency key for safe retries")
    ),
    request_body = CreatePaymentIntentRequest,
    responses(
        (status = 201, description = "PaymentIntent created", body = CreatePaymentIntentResponse),
        (status = 400, description = "Missing or invalid Idempotency-Key", body = crate::errors::ProblemDetails),
        (status = 401, description = "Invalid API key", body = crate::errors::ProblemDetails),
        (status = 403, description = "Merchant suspended", body = crate::errors::ProblemDetails),
        (status = 409, description = "Idempotency key currently in progress", body = crate::errors::ProblemDetails),
        (status = 413, description = "Body exceeds 64 KB", body = crate::errors::ProblemDetails),
        (status = 422, description = "Invalid input or idempotency payload mismatch", body = crate::errors::ProblemDetails)
    )
)]
pub async fn create_payment_intent(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    idem: IdempotencyKeyHeader,
    ApiJson {
        value: req,
        raw_bytes,
    }: ApiJson<CreatePaymentIntentRequest>,
) -> Result<Response, ApiError> {
    let amount = PositiveMinorUnits::new(req.amount_minor)?;
    let currency = Currency::from_str(req.currency.trim())?;
    let capture_raw = req
        .capture_method
        .as_deref()
        .or(req.capture_mode.as_deref())
        .unwrap_or("AUTOMATIC");
    let capture_method = CaptureMethod::from_str(capture_raw.trim())?;
    let metadata = req.metadata.unwrap_or_else(|| serde_json::json!({}));

    execute_idempotent(
        &state.pool,
        auth.merchant_id,
        "POST:/v1/payment_intents",
        &idem.0,
        &raw_bytes,
        || async {
            let created = state
                .payment_service
                .create_intent(CreateIntentInput {
                    merchant_id: auth.merchant_id,
                    amount,
                    currency,
                    capture_method,
                    customer_email: req.customer_email,
                    description: req.description,
                    metadata,
                    expires_in_seconds: req.expires_in_seconds,
                })
                .await?;

            let checkout_url = format!(
                "/pay/{}?secret={}",
                created.intent.id,
                created.client_secret()
            );
            let secret = created.client_secret().to_owned();
            let resp = CreatePaymentIntentResponse {
                intent: PaymentIntentDto::from(created.intent),
                client_secret: secret,
                checkout_url,
            };
            let json_val = serde_json::to_value(&resp)
                .map_err(|_| ApiError::internal("Failed to serialize PaymentIntent response"))?;
            Ok((StatusCode::CREATED, json_val))
        },
    )
    .await
}

/// `GET /v1/payment_intents` — lists payment intents strictly scoped to the authenticated merchant.
#[utoipa::path(
    get,
    path = "/v1/payment_intents",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(PaymentIntentListQuery),
    responses(
        (status = 200, description = "Paginated payment intents", body = PaymentIntentListResponse),
        (status = 401, description = "Unauthorized", body = crate::errors::ProblemDetails)
    )
)]
pub async fn list_payment_intents(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    Query(query): Query<PaymentIntentListQuery>,
) -> Result<Json<PaymentIntentListResponse>, ApiError> {
    list_payment_intents_for_merchant(&state, auth.merchant_id, query).await
}

/// Shared tenant-scoped listing helper used by both M2M and Portal routes.
pub async fn list_payment_intents_for_merchant(
    state: &AppState,
    merchant_id: MerchantId,
    query: PaymentIntentListQuery,
) -> Result<Json<PaymentIntentListResponse>, ApiError> {
    let status = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PaymentIntentStatus::from_str)
        .transpose()?;

    let currency = query
        .currency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Currency::from_str)
        .transpose()?;

    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);

    let rows = list_intents_filtered(
        &state.pool,
        &PaymentIntentFilter {
            merchant_id: Some(merchant_id),
            status,
            currency,
            provider_id: query.provider_id,
            search: query.search,
            limit,
            offset,
        },
    )
    .await?;

    let items: Vec<PaymentIntentDto> = rows.into_iter().map(Into::into).collect();
    let count = items.len();
    Ok(Json(PaymentIntentListResponse {
        items,
        count,
        limit,
        offset,
    }))
}

/// `GET /v1/payment_intents/{id}` — fetches a single tenant-scoped PaymentIntent with attempts and refunds.
#[utoipa::path(
    get,
    path = "/v1/payment_intents/{id}",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(("id" = Uuid, Path, description = "PaymentIntent ID")),
    responses(
        (status = 200, description = "PaymentIntent details", body = PaymentIntentDto),
        (status = 404, description = "Not found", body = crate::errors::ProblemDetails)
    )
)]
pub async fn get_payment_intent(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    Path(raw_id): Path<String>,
) -> Result<Json<PaymentIntentDto>, ApiError> {
    let intent_id = PaymentIntentId::from_uuid(parse_uuid_param(&raw_id, "id")?);
    let row = load_intent_for_merchant(&state.pool, intent_id, auth.merchant_id)
        .await?
        .ok_or_else(|| {
            ApiError::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found")
        })?;
    Ok(Json(load_intent_dto_with_details(&state, row).await?))
}

/// `POST /v1/payment_intents/{id}/capture` — captures an `AUTHORIZED` or `PARTIALLY_CAPTURED` intent.
#[utoipa::path(
    post,
    path = "/v1/payment_intents/{id}/capture",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(
        ("id" = Uuid, Path, description = "PaymentIntent ID"),
        ("Idempotency-Key" = String, Header, description = "Unique idempotency key")
    ),
    request_body = CapturePaymentIntentRequest,
    responses(
        (status = 200, description = "PaymentIntent captured", body = PaymentIntentDto),
        (status = 400, description = "Missing Idempotency-Key", body = crate::errors::ProblemDetails),
        (status = 404, description = "Not found", body = crate::errors::ProblemDetails),
        (status = 409, description = "Invalid state or concurrent conflict", body = crate::errors::ProblemDetails),
        (status = 422, description = "Validation error", body = crate::errors::ProblemDetails)
    )
)]
pub async fn capture_payment_intent(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    Path(raw_id): Path<String>,
    idem: IdempotencyKeyHeader,
    OptionalApiJson {
        value: req,
        raw_bytes,
    }: OptionalApiJson<CapturePaymentIntentRequest>,
) -> Result<Response, ApiError> {
    let intent_uuid = parse_uuid_param(&raw_id, "id")?;
    let intent_id = PaymentIntentId::from_uuid(intent_uuid);
    let amount = req.amount_minor.map(PositiveMinorUnits::new).transpose()?;
    let endpoint = format!("POST:/v1/payment_intents/{intent_uuid}/capture");

    execute_idempotent(
        &state.pool,
        auth.merchant_id,
        &endpoint,
        &idem.0,
        &raw_bytes,
        || async {
            let updated = state
                .payment_service
                .capture_intent(CaptureIntentInput {
                    merchant_id: Some(auth.merchant_id),
                    payment_intent_id: intent_id,
                    amount,
                    idempotency_key: Some(idem.0.clone()),
                })
                .await?;
            let dto = load_intent_dto_with_details(&state, updated).await?;
            let json_val = serde_json::to_value(&dto)
                .map_err(|_| ApiError::internal("Failed to serialize capture response"))?;
            Ok((StatusCode::OK, json_val))
        },
    )
    .await
}

/// `POST /v1/payment_intents/{id}/void` — voids an `AUTHORIZED` or `CREATED` intent.
#[utoipa::path(
    post,
    path = "/v1/payment_intents/{id}/void",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(
        ("id" = Uuid, Path, description = "PaymentIntent ID"),
        ("Idempotency-Key" = String, Header, description = "Unique idempotency key")
    ),
    request_body = VoidPaymentIntentRequest,
    responses(
        (status = 200, description = "PaymentIntent voided", body = PaymentIntentDto),
        (status = 400, description = "Missing Idempotency-Key", body = crate::errors::ProblemDetails),
        (status = 404, description = "Not found", body = crate::errors::ProblemDetails),
        (status = 409, description = "Invalid state or concurrent conflict", body = crate::errors::ProblemDetails)
    )
)]
pub async fn void_payment_intent(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    Path(raw_id): Path<String>,
    idem: IdempotencyKeyHeader,
    OptionalApiJson {
        value: _req,
        raw_bytes,
    }: OptionalApiJson<VoidPaymentIntentRequest>,
) -> Result<Response, ApiError> {
    let intent_uuid = parse_uuid_param(&raw_id, "id")?;
    let intent_id = PaymentIntentId::from_uuid(intent_uuid);
    let endpoint = format!("POST:/v1/payment_intents/{intent_uuid}/void");

    execute_idempotent(
        &state.pool,
        auth.merchant_id,
        &endpoint,
        &idem.0,
        &raw_bytes,
        || async {
            let updated = state
                .payment_service
                .void_intent(VoidIntentInput {
                    merchant_id: Some(auth.merchant_id),
                    payment_intent_id: intent_id,
                    idempotency_key: Some(idem.0.clone()),
                })
                .await?;
            let dto = load_intent_dto_with_details(&state, updated).await?;
            let json_val = serde_json::to_value(&dto)
                .map_err(|_| ApiError::internal("Failed to serialize void response"))?;
            Ok((StatusCode::OK, json_val))
        },
    )
    .await
}

/// `POST /v1/refunds` — creates a full or partial refund against a captured PaymentIntent.
#[utoipa::path(
    post,
    path = "/v1/refunds",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Unique idempotency key")
    ),
    request_body = CreateRefundRequest,
    responses(
        (status = 201, description = "Refund created", body = RefundResponse),
        (status = 400, description = "Missing Idempotency-Key", body = crate::errors::ProblemDetails),
        (status = 404, description = "PaymentIntent not found", body = crate::errors::ProblemDetails),
        (status = 422, description = "Refund exceeds captured amount or validation error", body = crate::errors::ProblemDetails)
    )
)]
pub async fn create_refund(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    idem: IdempotencyKeyHeader,
    ApiJson {
        value: req,
        raw_bytes,
    }: ApiJson<CreateRefundRequest>,
) -> Result<Response, ApiError> {
    let amount = req.amount_minor.map(PositiveMinorUnits::new).transpose()?;
    let intent_id = PaymentIntentId::from_uuid(req.payment_intent_id);

    execute_idempotent(
        &state.pool,
        auth.merchant_id,
        "POST:/v1/refunds",
        &idem.0,
        &raw_bytes,
        || async {
            let result = state
                .payment_service
                .create_refund(CreateRefundInput {
                    merchant_id: Some(auth.merchant_id),
                    payment_intent_id: intent_id,
                    amount,
                    reason: req.reason,
                    idempotency_key: Some(idem.0.clone()),
                })
                .await?;

            let resp = RefundResponse {
                refund: RefundDto::from(result.refund),
                intent: PaymentIntentDto::from(result.intent),
            };
            let json_val = serde_json::to_value(&resp)
                .map_err(|_| ApiError::internal("Failed to serialize refund response"))?;
            Ok((StatusCode::CREATED, json_val))
        },
    )
    .await
}

/// `GET /v1/balances` — returns pending and settled merchant ledger balances by currency.
#[utoipa::path(
    get,
    path = "/v1/balances",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    responses(
        (status = 200, description = "Merchant ledger balances", body = Vec<MerchantBalanceDto>)
    )
)]
pub async fn get_balances(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
) -> Result<Json<Vec<MerchantBalanceDto>>, ApiError> {
    let balances = ledger::get_merchant_balances(&state.pool, auth.merchant_id).await?;
    Ok(Json(balances.into_iter().map(Into::into).collect()))
}

/// `GET /v1/ledger/entries` — returns paginated double-entry ledger lines for the merchant.
#[utoipa::path(
    get,
    path = "/v1/ledger/entries",
    tag = "Payments (M2M)",
    security(("bearer_api_key" = [])),
    params(PaginationQuery),
    responses(
        (status = 200, description = "Merchant ledger entries", body = Vec<MerchantLedgerEntryDto>)
    )
)]
pub async fn get_ledger_entries(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<Vec<MerchantLedgerEntryDto>>, ApiError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let entries =
        ledger::list_merchant_entries(&state.pool, auth.merchant_id, limit, offset).await?;
    Ok(Json(entries.into_iter().map(Into::into).collect()))
}

/// `POST /v1/webhooks/endpoints` — creates a merchant webhook endpoint and returns its `whsec_...` secret once.
#[utoipa::path(
    post,
    path = "/v1/webhooks/endpoints",
    tag = "Webhooks (M2M)",
    security(("bearer_api_key" = [])),
    request_body = CreateWebhookEndpointRequest,
    responses(
        (status = 201, description = "Webhook endpoint created", body = CreatedWebhookEndpointResponse),
        (status = 422, description = "Invalid webhook URL", body = crate::errors::ProblemDetails)
    )
)]
pub async fn create_webhook_endpoint(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    ApiJson { value: req, .. }: ApiJson<CreateWebhookEndpointRequest>,
) -> Result<(StatusCode, Json<CreatedWebhookEndpointResponse>), ApiError> {
    create_webhook_endpoint_for_merchant(&state, auth.merchant_id, req).await
}

/// Shared webhook endpoint creation helper used by both M2M and Portal routes.
pub async fn create_webhook_endpoint_for_merchant(
    state: &AppState,
    merchant_id: MerchantId,
    req: CreateWebhookEndpointRequest,
) -> Result<(StatusCode, Json<CreatedWebhookEndpointResponse>), ApiError> {
    let parsed_url = Url::parse(req.url.trim()).map_err(|_| {
        ApiError::unprocessable(
            "INVALID_WEBHOOK_URL",
            "Webhook URL must be a valid HTTP/HTTPS URL",
        )
    })?;
    if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err(ApiError::unprocessable(
            "INVALID_WEBHOOK_URL",
            "Webhook URL scheme must be http or https",
        ));
    }

    let enabled_events = req
        .enabled_events
        .or(req.events)
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| vec!["*".to_owned()]);

    let secret = generate_webhook_secret()?;
    let row = create_endpoint(
        &state.pool,
        &NewWebhookEndpoint {
            id: None,
            merchant_id,
            url: parsed_url.to_string(),
            signing_secret_encrypted: Redacted::new(secret.clone()),
            enabled_events,
            is_active: true,
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedWebhookEndpointResponse {
            endpoint: WebhookEndpointDto::from(row),
            signing_secret: secret,
        }),
    ))
}

/// `GET /v1/webhooks/endpoints` — lists configured webhook endpoints for the merchant (masked secrets).
#[utoipa::path(
    get,
    path = "/v1/webhooks/endpoints",
    tag = "Webhooks (M2M)",
    security(("bearer_api_key" = [])),
    responses(
        (status = 200, description = "Webhook endpoints", body = Vec<WebhookEndpointDto>)
    )
)]
pub async fn list_webhook_endpoints(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
) -> Result<Json<Vec<WebhookEndpointDto>>, ApiError> {
    let rows = list_endpoints_for_merchant(&state.pool, auth.merchant_id).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

/// `POST /v1/webhooks/deliveries/{id}/replay` — requeues an outbox event for immediate webhook delivery.
#[utoipa::path(
    post,
    path = "/v1/webhooks/deliveries/{id}/replay",
    tag = "Webhooks (M2M)",
    security(("bearer_api_key" = [])),
    params(("id" = Uuid, Path, description = "Webhook delivery ID")),
    responses(
        (status = 200, description = "Delivery requeued", body = WebhookReplayResponse),
        (status = 404, description = "Delivery not found", body = crate::errors::ProblemDetails)
    )
)]
pub async fn replay_webhook_delivery(
    State(state): State<AppState>,
    auth: MerchantApiAuth,
    Path(raw_id): Path<String>,
) -> Result<Json<WebhookReplayResponse>, ApiError> {
    replay_delivery_for_merchant(&state, auth.merchant_id, &raw_id).await
}

/// Shared tenant-scoped webhook delivery replay helper.
pub async fn replay_delivery_for_merchant(
    state: &AppState,
    merchant_id: MerchantId,
    raw_delivery_id: &str,
) -> Result<Json<WebhookReplayResponse>, ApiError> {
    let delivery_id = parse_uuid_param(raw_delivery_id, "delivery_id")?;
    let delivery = get_delivery_for_merchant(&state.pool, merchant_id, delivery_id)
        .await?
        .ok_or_else(|| ApiError::not_found("DELIVERY_NOT_FOUND", "Webhook delivery not found"))?;

    requeue_for_manual_replay(&state.pool, merchant_id, delivery.outbox_event_id).await?;

    Ok(Json(WebhookReplayResponse {
        outbox_event_id: delivery.outbox_event_id.into_uuid(),
        status: "PENDING".to_owned(),
    }))
}

/// `GET /v1/checkout/{intent_id}` — returns a sanitized public summary for the Hosted Checkout page.
#[utoipa::path(
    get,
    path = "/v1/checkout/{intent_id}",
    tag = "Hosted Checkout",
    params(
        ("intent_id" = Uuid, Path, description = "PaymentIntent ID"),
        CheckoutSecretQuery
    ),
    responses(
        (status = 200, description = "Sanitized checkout intent summary", body = PublicCheckoutIntentDto),
        (status = 401, description = "Invalid client_secret", body = crate::errors::ProblemDetails),
        (status = 404, description = "PaymentIntent not found", body = crate::errors::ProblemDetails)
    )
)]
pub async fn get_checkout_intent(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    Query(query): Query<CheckoutSecretQuery>,
    headers: HeaderMap,
) -> Result<Json<PublicCheckoutIntentDto>, ApiError> {
    let intent_id = PaymentIntentId::from_uuid(parse_uuid_param(&raw_id, "intent_id")?);
    let row = load_intent_by_id(&state.pool, intent_id)
        .await?
        .ok_or_else(|| {
            ApiError::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found")
        })?;

    let supplied_secret = query.client_secret.as_deref().or_else(|| {
        headers
            .get(&CHECKOUT_SECRET_HEADER)
            .and_then(|v| v.to_str().ok())
    });
    if let Some(secret) = supplied_secret {
        verify_checkout_secret(&row, secret)?;
    }

    let merchant_name = get_merchant(&state.pool, row.merchant_id)
        .await?
        .map_or_else(|| "AegisPay Merchant".to_owned(), |m| m.name);

    let (card_brand, card_last4) = match &row.card {
        Some(card) => (
            Some(card.brand.as_str().to_owned()),
            Some(card.last4.clone()),
        ),
        None => (None, None),
    };

    let attempts = list_attempts_for_intent(&state.pool, row.id).await?;
    let auth_code = attempts.iter().rev().find_map(|a| a.auth_code.clone());

    Ok(Json(PublicCheckoutIntentDto {
        id: row.id.into_uuid(),
        merchant_name,
        amount_minor: row.amount_minor,
        currency: row.currency.as_str().to_owned(),
        status: row.status.as_str().to_owned(),
        capture_method: row.capture_method.as_str().to_owned(),
        description: row.description,
        card_brand,
        card_last4,
        auth_code,
        three_ds_required: row.status == PaymentIntentStatus::RequiresAction,
        next_action: row.next_action,
        failure_code: row.failure_code.map(|c| c.as_str().to_owned()),
        failure_message: row.failure_message,
        environment: "sandbox".to_owned(),
        created_at: row.created_at,
        expires_at: row.expires_at,
    }))
}

/// `POST /v1/payment_intents/{id}/confirm` — confirms a PaymentIntent with a vault token and `client_secret` (or M2M API key).
#[utoipa::path(
    post,
    path = "/v1/payment_intents/{id}/confirm",
    tag = "Hosted Checkout",
    params(("id" = Uuid, Path, description = "PaymentIntent ID")),
    request_body = ConfirmPaymentIntentRequest,
    responses(
        (status = 200, description = "PaymentIntent confirmation completed", body = ConfirmPaymentIntentResponse),
        (status = 202, description = "Upstream timeout; queued for reconciliation (UNKNOWN_PENDING_RECON)", body = ConfirmPaymentIntentResponse),
        (status = 401, description = "Missing or invalid client_secret / API key", body = crate::errors::ProblemDetails),
        (status = 404, description = "PaymentIntent not found", body = crate::errors::ProblemDetails),
        (status = 422, description = "Validation error", body = crate::errors::ProblemDetails),
        (status = 429, description = "Rate limit exceeded", body = crate::errors::ProblemDetails)
    )
)]
pub async fn confirm_payment_intent(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    idem: OptionalIdempotencyKeyHeader,
    ClientIp(client_ip): ClientIp,
    headers: HeaderMap,
    ApiJson {
        value: req,
        raw_bytes,
    }: ApiJson<ConfirmPaymentIntentRequest>,
) -> Result<Response, ApiError> {
    state
        .rate_limiter
        .check(
            "checkout_confirm",
            &client_ip,
            state.rate_limiter.config().checkout_confirm,
        )
        .await?;

    let intent_uuid = parse_uuid_param(&raw_id, "id")?;
    let intent_id = PaymentIntentId::from_uuid(intent_uuid);

    let has_bearer = extract_bearer_token(&headers).is_some();
    let (merchant_scope, client_secret) = if has_bearer {
        let auth = authenticate_api_key(&state, &headers).await?;
        (Some(auth.merchant_id), None)
    } else {
        let secret = req
            .client_secret
            .as_deref()
            .or_else(|| {
                headers
                    .get(&CHECKOUT_SECRET_HEADER)
                    .and_then(|v| v.to_str().ok())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApiError::unauthorized(
                    "MISSING_CLIENT_SECRET",
                    "client_secret or Bearer API key is required to confirm a PaymentIntent",
                )
            })?
            .to_owned();
        (None, Some(Redacted::new(secret)))
    };

    let card = parse_confirm_card(&req)?;

    let row_for_scope = match merchant_scope {
        Some(mid) => load_intent_for_merchant(&state.pool, intent_id, mid).await?,
        None => load_intent_by_id(&state.pool, intent_id).await?,
    }
    .ok_or_else(|| ApiError::not_found("PAYMENT_INTENT_NOT_FOUND", "Payment intent not found"))?;

    if let Some(ref secret) = client_secret {
        verify_checkout_secret(&row_for_scope, secret.expose())?;
    }

    let endpoint = format!("POST:/v1/payment_intents/{intent_uuid}/confirm");
    let run_confirm = || async {
        let result = state
            .payment_service
            .confirm_intent(ConfirmIntentInput {
                merchant_id: merchant_scope,
                payment_intent_id: intent_id,
                card,
                client_secret,
                three_ds_otp: req.three_ds_otp,
                idempotency_key: idem.0.clone(),
            })
            .await?;

        let status = if result.intent.status == PaymentIntentStatus::UnknownPendingRecon {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        };

        let resp = ConfirmPaymentIntentResponse {
            intent: PaymentIntentDto::from(result.intent),
            attempts: result.attempts.into_iter().map(Into::into).collect(),
        };
        let json_val = serde_json::to_value(&resp)
            .map_err(|_| ApiError::internal("Failed to serialize confirm response"))?;
        Ok((status, json_val))
    };

    if let Some(ref idem_key) = idem.0 {
        execute_idempotent(
            &state.pool,
            row_for_scope.merchant_id,
            &endpoint,
            idem_key,
            &raw_bytes,
            run_confirm,
        )
        .await
    } else {
        let (status, json_val) = run_confirm().await?;
        Ok((status, Json(json_val)).into_response())
    }
}
