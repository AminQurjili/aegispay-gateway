export type SupportedCurrency = "USD" | "EUR" | "GBP" | "AED" | "KWD" | "JPY";

export type PaymentIntentStatus =
  | "CREATED"
  | "REQUIRES_ACTION"
  | "AUTHORIZING"
  | "AUTHORIZED"
  | "UNKNOWN_PENDING_RECON"
  | "CAPTURED"
  | "PARTIALLY_CAPTURED"
  | "VOIDED"
  | "PARTIALLY_REFUNDED"
  | "REFUNDED"
  | "FAILED";

export type CaptureMethod = "AUTOMATIC" | "MANUAL";

export type CardBrand = "VISA" | "MASTERCARD" | "AMEX" | "DISCOVER" | "UNKNOWN";

export type UserRole =
  | "MERCHANT_OWNER"
  | "MERCHANT_FINANCE"
  | "MERCHANT_DEV"
  | "OPS_VIEWER"
  | "OPS_RISK"
  | "SUPER_ADMIN";

export type EnvironmentMode = "sandbox" | "live";

export type CircuitState = "CLOSED" | "OPEN" | "HALF_OPEN";

export interface Rfc9457Problem {
  type: string;
  title: string;
  status: number;
  detail: string;
  instance?: string;
  request_id?: string;
  code?: string;
}

export interface AuthUser {
  user_id: string;
  id: string;
  email: string;
  role: UserRole;
  merchant_id: string | null;
  merchant_name?: string | null;
}

export interface LoginRequest {
  email: string;
  password: string;
}

export interface LoginResponse {
  user_id: string;
  email: string;
  role: UserRole;
  merchant_id: string | null;
  user: AuthUser;
}

export interface CardSummary {
  token_id: string;
  bin: string;
  last4: string;
  brand: CardBrand | string;
  exp_month: number;
  exp_year: number;
}

export interface PaymentAttempt {
  id: string;
  payment_intent_id: string;
  attempt_number: number;
  provider_id: string;
  pop_name: string;
  status: string;
  pop_reference: string | null;
  auth_code: string | null;
  canonical_decline_code: string | null;
  raw_provider_code: string | null;
  latency_ms: number | null;
  created_at: string;
  updated_at: string;
}

export interface Refund {
  id: string;
  payment_intent_id: string;
  merchant_id: string;
  amount_minor: number;
  currency: SupportedCurrency;
  status: string;
  reason: string | null;
  pop_reference: string | null;
  created_at: string;
  updated_at: string;
}

export interface MerchantLedgerEntry {
  entry_id: string;
  journal_id: string;
  payment_intent_id: string | null;
  event_type: string;
  journal_status: string;
  description: string;
  account_code: string;
  direction: "DEBIT" | "CREDIT";
  amount_minor: number;
  currency: SupportedCurrency;
  created_at: string;
}

export interface PaymentIntent {
  id: string;
  merchant_id: string;
  amount_minor: number;
  authorized_minor: number;
  captured_minor: number;
  refunded_minor: number;
  currency: SupportedCurrency;
  capture_method: CaptureMethod;
  status: PaymentIntentStatus;
  card: CardSummary | null;
  customer_email: string | null;
  description: string | null;
  metadata: Record<string, unknown>;
  next_action: Record<string, unknown> | null;
  failure_code: string | null;
  failure_message: string | null;
  version: number;
  expires_at: string;
  created_at: string;
  updated_at: string;
  attempts?: PaymentAttempt[];
  refunds?: Refund[];
  ledger_entries?: MerchantLedgerEntry[];
}

export interface PaymentIntentListResponse {
  items: PaymentIntent[];
  count: number;
  limit: number;
  offset: number;
}

export interface SandboxCheckoutRequest {
  amount_minor?: number;
  currency?: SupportedCurrency;
  capture_method?: CaptureMethod;
  description?: string;
  customer_email?: string;
}

export interface CreatePaymentIntentResponse {
  intent: PaymentIntent;
  client_secret: string;
  checkout_url: string;
}

export interface PublicCheckoutIntent {
  id: string;
  merchant_name: string;
  amount_minor: number;
  currency: SupportedCurrency;
  status: PaymentIntentStatus;
  capture_method: CaptureMethod;
  description: string | null;
  card_brand: string | null;
  card_last4: string | null;
  auth_code: string | null;
  next_action: Record<string, unknown> | null;
  three_ds_required: boolean;
  failure_code: string | null;
  failure_message: string | null;
  environment: EnvironmentMode | string;
  created_at: string;
  expires_at: string;
}

export interface ConfirmPaymentIntentRequest {
  client_secret?: string;
  token_id?: string;
  bin?: string;
  last4?: string;
  brand?: string;
  exp_month?: number;
  exp_year?: number;
  three_ds_otp?: string;
  customer_email?: string;
}

export interface ConfirmPaymentIntentResponse {
  intent: PaymentIntent;
  attempts: PaymentAttempt[];
}

export interface CapturePaymentIntentRequest {
  amount_minor?: number;
}

export interface VoidPaymentIntentRequest {
  reason?: string;
}

export interface CreateRefundRequest {
  payment_intent_id: string;
  amount_minor?: number;
  reason?: string;
}

export interface RefundResponse {
  refund: Refund;
  intent: PaymentIntent;
}

export interface VaultTokenizeRequest {
  pan: string;
  exp_month: number;
  exp_year: number;
  cvv: string;
  cardholder_name?: string;
}

export interface VaultTokenizeResponse {
  token_id: string;
  bin: string;
  last4: string;
  brand: CardBrand;
  exp_month: number;
  exp_year: number;
  fingerprint: string;
}

export interface MerchantBalance {
  currency: SupportedCurrency;
  pending_minor: number;
  posted_minor: number;
  available_minor: number;
}

export interface TimeSeriesPoint {
  bucket: string;
  gross_volume_minor: number;
  auth_rate_pct: number;
  approved_count: number;
  declined_count: number;
}

export interface DeclineBreakdown {
  code: string;
  count: number;
}

export interface PortalOverviewResponse {
  currency: SupportedCurrency;
  gross_volume_minor: number;
  auth_rate_pct: number;
  net_available_minor: number;
  pending_auths_minor: number;
  total_intents: number;
  approved_count: number;
  declined_count: number;
  pending_recon_count: number;
  balances: MerchantBalance[];
  time_series: TimeSeriesPoint[];
  decline_reasons: DeclineBreakdown[];
  recent_payments: PaymentIntent[];
}

export interface ApiKeySummary {
  id: string;
  merchant_id: string;
  name: string;
  key_prefix: string;
  scopes: string[];
  revoked_at: string | null;
  last_used_at: string | null;
  created_at: string;
}

export interface CreatedApiKeyResponse {
  key: ApiKeySummary;
  plaintext_secret: string;
}

export interface WebhookEndpoint {
  id: string;
  merchant_id: string;
  url: string;
  enabled_events: string[];
  is_active: boolean;
  signing_secret_prefix: string;
  created_at: string;
  updated_at: string;
}

export interface CreatedWebhookEndpointResponse {
  endpoint: WebhookEndpoint;
  signing_secret: string;
}

export interface WebhookDelivery {
  id: string;
  outbox_event_id: string;
  webhook_endpoint_id: string;
  attempt_number: number;
  http_status: number | null;
  response_body_excerpt: string | null;
  latency_ms: number | null;
  succeeded: boolean;
  error_message: string | null;
  created_at: string;
}

export interface WebhookReplayResponse {
  outbox_event_id: string;
  status: string;
}

export interface MerchantSettings {
  id: string;
  name: string;
  slug: string;
  status: "ACTIVE" | "SUSPENDED" | "ONBOARDING";
  default_currency: SupportedCurrency;
  fee_bps: number;
  fee_fixed_minor: number;
  auto_failover_enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface CreateMerchantRequest {
  name: string;
  slug: string;
  default_currency?: SupportedCurrency;
  fee_bps?: number;
  fee_fixed_minor?: number;
  auto_failover_enabled?: boolean;
  owner_email: string;
  owner_password: string;
}

export interface CreateMerchantResponse {
  merchant: MerchantSettings;
  owner_user: AuthUser;
}

export interface UpdateMerchantAdminRequest {
  fee_bps?: number;
  fee_fixed_minor?: number;
  status?: "ACTIVE" | "SUSPENDED" | "ONBOARDING";
  auto_failover_enabled?: boolean;
}

export interface PopConnector {
  id: string;
  provider_id: string;
  display_name: string;
  priority: number;
  supported_currencies: string[];
  enabled: boolean;
  cost_bps: number;
  cost_fixed_minor: number;
  circuit_state: CircuitState;
  consecutive_failures: number;
  opened_at: string | null;
  last_error: string | null;
  updated_at: string;
}

export interface UpdatePopConnectorRequest {
  priority?: number;
  enabled?: boolean;
  cost_bps?: number;
  cost_fixed_minor?: number;
  supported_currencies?: string[];
}

export interface FaultInjectionRequest {
  provider_id: string;
  force_503: boolean;
}

export interface TrialBalanceCurrency {
  currency: SupportedCurrency;
  total_debits_minor: number;
  total_credits_minor: number;
  variance_minor: number;
  is_balanced: boolean;
}

export interface AccountGroupBalance {
  account_group: string;
  account_type: "ASSET" | "LIABILITY" | "EQUITY" | "REVENUE" | "EXPENSE";
  currency: SupportedCurrency;
  pending_minor: number;
  posted_minor: number;
}

export interface TrialBalanceResponse {
  is_balanced: boolean;
  currencies: TrialBalanceCurrency[];
  account_groups: AccountGroupBalance[];
}

export interface LedgerJournalSummary {
  id: string;
  idempotency_key: string;
  payment_intent_id: string | null;
  reverses_journal_id: string | null;
  event_type: string;
  status: string;
  description: string;
  created_at: string;
}

export interface LedgerEntryDetail {
  id: string;
  journal_id: string;
  account_id: string;
  account_code: string;
  account_group: string;
  account_type: string;
  direction: "DEBIT" | "CREDIT";
  amount_minor: number;
  currency: SupportedCurrency;
  created_at: string;
}

export interface LedgerJournalWithEntries {
  journal: LedgerJournalSummary;
  entries: LedgerEntryDetail[];
}

export interface ReconQueueItem {
  intent: PaymentIntent;
  merchant_name: string;
  age_seconds: number;
  attempts: PaymentAttempt[];
}

export interface ResolveReconRequest {
  resolution: "AUTHORIZED" | "CAPTURED" | "VOIDED" | "FAILED";
  reason: string;
  ticket_ref?: string;
  pop_reference?: string;
  auth_code?: string;
  captured_amount_minor?: number;
  decline_code?: string;
}

export interface AuditLogEntry {
  id: string;
  actor_user_id: string | null;
  actor_role: string;
  actor_ip: string | null;
  actor_user_agent: string | null;
  action: string;
  resource_type: string;
  resource_id: string | null;
  diff: Record<string, unknown>;
  created_at: string;
}

export interface AdminOverviewResponse {
  global_gmv_minor: number;
  auth_rate_pct: number;
  net_margin_minor: number;
  active_merchants: number;
  open_recon_count: number;
  open_circuit_breakers: number;
  trial_balance_balanced: boolean;
  trial_balance: TrialBalanceCurrency[];
  connectors: PopConnector[];
}

export interface ServiceHealthItem {
  name: string;
  status: "healthy" | "degraded" | "down";
  latency_ms: number | null;
  detail?: string;
}

export interface SystemStatusResponse {
  overall_status: "healthy" | "degraded" | "down";
  checked_at: string;
  services: ServiceHealthItem[];
}
