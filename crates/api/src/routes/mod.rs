//! Route assembly and OpenAPI 3.1 specification.

use axum::{
    Router,
    routing::{delete, get, patch, post},
};
use utoipa::openapi::security::{Http, HttpAuthScheme, SecurityScheme};
use utoipa::{Modify, OpenApi};

use crate::AppState;
use crate::dto::{
    AccountGroupBalanceDto, AdminOverviewResponse, ApiKeyDto, AuditLogDto, AuthUserDto,
    CapturePaymentIntentRequest, CardSummaryDto, ConfirmPaymentIntentRequest,
    ConfirmPaymentIntentResponse, CreateApiKeyRequest, CreateMerchantRequest,
    CreateMerchantResponse, CreatePaymentIntentRequest, CreatePaymentIntentResponse,
    CreateRefundRequest, CreateWebhookEndpointRequest, CreatedApiKeyResponse,
    CreatedWebhookEndpointResponse, DeclineBreakdownDto, FaultInjectionRequest, HealthResponse,
    LedgerEntryDetailDto, LedgerJournalSummaryDto, LedgerJournalWithEntriesDto, LoginRequest,
    LoginResponse, LogoutResponse, MerchantBalanceDto, MerchantLedgerEntryDto, MerchantSettingsDto,
    PaymentAttemptDto, PaymentIntentDto, PaymentIntentListResponse, PopConnectorDto,
    PortalOverviewResponse, PublicCheckoutIntentDto, ReadyResponse, ReconQueueItemDto, RefundDto,
    RefundResponse, ResolveReconRequest, SandboxCheckoutRequest, ServiceHealthItem,
    SystemStatusResponse, TimeSeriesPointDto, ToggleWebhookEndpointRequest,
    TrialBalanceCurrencyDto, TrialBalanceResponse, UpdateMerchantAdminRequest,
    UpdateMerchantSettingsRequest, UpdatePopConnectorRequest, VoidPaymentIntentRequest,
    WebhookDeliveryDto, WebhookEndpointDto, WebhookReplayResponse,
};
use crate::errors::ProblemDetails;
use crate::metrics;

pub mod admin;
pub mod auth;
pub mod payments;
pub mod portal;
pub mod public;

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_api_key",
                SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)),
            );
        }
    }
}

/// OpenAPI 3.1 specification for the AegisPay Gateway REST API.
#[derive(Debug, OpenApi)]
#[openapi(
    info(
        title = "AegisPay Payment Gateway API",
        version = "1.0.0",
        description = "PCI-isolated international payment gateway API with double-entry accounting, Stripe-grade idempotency, and PoP failover."
    ),
    modifiers(&SecurityAddon),
    paths(
        public::healthz,
        public::readyz,
        public::public_status,
        public::public_sandbox_checkout,
        metrics::metrics_handler,
        auth::login,
        auth::logout,
        auth::me,
        payments::create_payment_intent,
        payments::list_payment_intents,
        payments::get_payment_intent,
        payments::capture_payment_intent,
        payments::void_payment_intent,
        payments::create_refund,
        payments::get_balances,
        payments::get_ledger_entries,
        payments::create_webhook_endpoint,
        payments::list_webhook_endpoints,
        payments::replay_webhook_delivery,
        payments::get_checkout_intent,
        payments::confirm_payment_intent,
        portal::overview,
        admin::overview,
        admin::list_admin_merchants,
        admin::create_admin_merchant,
        admin::update_admin_merchant,
        admin::list_admin_audit_logs
    ),
    components(
        schemas(
            ProblemDetails,
            HealthResponse,
            ServiceHealthItem,
            ReadyResponse,
            SystemStatusResponse,
            LoginRequest,
            AuthUserDto,
            LoginResponse,
            LogoutResponse,
            CardSummaryDto,
            PaymentAttemptDto,
            RefundDto,
            PaymentIntentDto,
            CreatePaymentIntentRequest,
            SandboxCheckoutRequest,
            CreatePaymentIntentResponse,
            PaymentIntentListResponse,
            CapturePaymentIntentRequest,
            VoidPaymentIntentRequest,
            CreateRefundRequest,
            RefundResponse,
            PublicCheckoutIntentDto,
            ConfirmPaymentIntentRequest,
            ConfirmPaymentIntentResponse,
            MerchantBalanceDto,
            MerchantLedgerEntryDto,
            CreateWebhookEndpointRequest,
            WebhookEndpointDto,
            CreatedWebhookEndpointResponse,
            ToggleWebhookEndpointRequest,
            WebhookDeliveryDto,
            WebhookReplayResponse,
            CreateApiKeyRequest,
            ApiKeyDto,
            CreatedApiKeyResponse,
            TimeSeriesPointDto,
            DeclineBreakdownDto,
            PortalOverviewResponse,
            MerchantSettingsDto,
            UpdateMerchantSettingsRequest,
            CreateMerchantRequest,
            CreateMerchantResponse,
            UpdateMerchantAdminRequest,
            PopConnectorDto,
            UpdatePopConnectorRequest,
            FaultInjectionRequest,
            TrialBalanceCurrencyDto,
            AccountGroupBalanceDto,
            TrialBalanceResponse,
            LedgerJournalSummaryDto,
            LedgerEntryDetailDto,
            LedgerJournalWithEntriesDto,
            AdminOverviewResponse,
            ReconQueueItemDto,
            ResolveReconRequest,
            AuditLogDto
        )
    )
)]
pub struct ApiDoc;

/// Builds the full Axum route tree (without outer middleware layers).
pub fn api_routes() -> Router<AppState> {
    Router::new()
        // Public / Ops
        .route("/healthz", get(public::healthz))
        .route("/readyz", get(public::readyz))
        .route("/v1/public/status", get(public::public_status))
        .route(
            "/v1/public/sandbox/checkout",
            post(public::public_sandbox_checkout),
        )
        .route("/openapi.json", get(public::openapi_json))
        .route("/docs", get(public::docs_html))
        .route("/metrics", get(metrics::metrics_handler))
        // Session Auth
        .route("/v1/auth/login", post(auth::login))
        .route("/v1/auth/logout", post(auth::logout))
        .route("/v1/auth/me", get(auth::me))
        // Merchant M2M
        .route(
            "/v1/payment_intents",
            post(payments::create_payment_intent).get(payments::list_payment_intents),
        )
        .route(
            "/v1/payment_intents/{id}",
            get(payments::get_payment_intent),
        )
        .route(
            "/v1/payment_intents/{id}/capture",
            post(payments::capture_payment_intent),
        )
        .route(
            "/v1/payment_intents/{id}/void",
            post(payments::void_payment_intent),
        )
        .route("/v1/refunds", post(payments::create_refund))
        .route("/v1/balances", get(payments::get_balances))
        .route("/v1/ledger/entries", get(payments::get_ledger_entries))
        .route(
            "/v1/webhooks/endpoints",
            post(payments::create_webhook_endpoint).get(payments::list_webhook_endpoints),
        )
        .route(
            "/v1/webhooks/deliveries/{id}/replay",
            post(payments::replay_webhook_delivery),
        )
        // Hosted Checkout
        .route(
            "/v1/checkout/{intent_id}",
            get(payments::get_checkout_intent),
        )
        .route(
            "/v1/payment_intents/{id}/confirm",
            post(payments::confirm_payment_intent),
        )
        // Merchant Portal
        .route("/v1/portal/overview", get(portal::overview))
        .route("/v1/portal/payments", get(portal::list_payments))
        .route("/v1/portal/payments/{id}", get(portal::get_payment))
        .route(
            "/v1/portal/payments/{id}/capture",
            post(portal::capture_payment),
        )
        .route("/v1/portal/payments/{id}/void", post(portal::void_payment))
        .route("/v1/portal/refunds", post(portal::create_refund))
        .route("/v1/portal/balances", get(portal::get_balances))
        .route("/v1/portal/ledger/entries", get(portal::get_ledger_entries))
        .route(
            "/v1/portal/ledger/export.csv",
            get(portal::export_ledger_csv),
        )
        .route(
            "/v1/portal/api-keys",
            get(portal::list_api_keys).post(portal::create_portal_api_key),
        )
        .route(
            "/v1/portal/api-keys/{id}",
            delete(portal::delete_portal_api_key),
        )
        .route(
            "/v1/portal/webhooks/endpoints",
            get(portal::list_webhooks).post(portal::create_webhook),
        )
        .route(
            "/v1/portal/webhooks/endpoints/{id}",
            patch(portal::patch_webhook),
        )
        .route(
            "/v1/portal/webhooks/deliveries",
            get(portal::list_webhook_deliveries),
        )
        .route(
            "/v1/portal/webhooks/deliveries/{id}/replay",
            post(portal::replay_webhook),
        )
        .route(
            "/v1/portal/settings",
            get(portal::get_settings).patch(portal::update_settings),
        )
        .route(
            "/v1/portal/sandbox/checkout",
            post(portal::portal_sandbox_checkout),
        )
        // Back Office Admin
        .route("/v1/admin/overview", get(admin::overview))
        .route(
            "/v1/admin/merchants",
            get(admin::list_admin_merchants).post(admin::create_admin_merchant),
        )
        .route(
            "/v1/admin/merchants/{id}",
            patch(admin::update_admin_merchant),
        )
        .route("/v1/admin/connectors", get(admin::list_connectors))
        .route(
            "/v1/admin/connectors/{provider_id}",
            patch(admin::update_connector),
        )
        .route(
            "/v1/admin/connectors/{provider_id}/circuit-breaker/reset",
            post(admin::reset_connector_circuit_breaker),
        )
        .route(
            "/v1/admin/connectors/fault-injection",
            post(admin::set_fault_injection),
        )
        .route(
            "/v1/admin/ledger/trial-balance",
            get(admin::get_trial_balance),
        )
        .route("/v1/admin/ledger/journals", get(admin::list_admin_journals))
        .route(
            "/v1/admin/ledger/journals/{id}",
            get(admin::get_admin_journal),
        )
        .route("/v1/admin/recon/queue", get(admin::list_recon_queue))
        .route(
            "/v1/admin/recon/{intent_id}/inquire",
            post(admin::inquire_recon_intent),
        )
        .route(
            "/v1/admin/recon/{intent_id}/resolve",
            post(admin::resolve_recon_intent),
        )
        .route("/v1/admin/audit-logs", get(admin::list_admin_audit_logs))
}
