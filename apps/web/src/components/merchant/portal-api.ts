import { API_BASE_URL, apiFetch } from "@/lib/api-client";
import { getCurrencyMetadata } from "@/lib/money";
import type {
  ApiKeySummary,
  CapturePaymentIntentRequest,
  CreatedApiKeyResponse,
  CreatedWebhookEndpointResponse,
  CreatePaymentIntentResponse,
  CreateRefundRequest,
  MerchantBalance,
  MerchantLedgerEntry,
  MerchantSettings,
  PaymentIntent,
  PaymentIntentListResponse,
  PortalOverviewResponse,
  RefundResponse,
  SandboxCheckoutRequest,
  SupportedCurrency,
  VoidPaymentIntentRequest,
  WebhookDelivery,
  WebhookEndpoint,
  WebhookReplayResponse,
} from "@/lib/types";

export const SUPPORTED_CURRENCIES: readonly SupportedCurrency[] = [
  "USD",
  "EUR",
  "GBP",
  "AED",
  "KWD",
  "JPY",
] as const;

export const POP_PROVIDERS = [
  { id: "pop_sim_primary", label: "PoP Simulator Primary" },
  { id: "pop_sim_backup", label: "PoP Simulator Backup" },
  { id: "pop_stripe", label: "Stripe Adapter" },
] as const;

export const WEBHOOK_EVENT_OPTIONS = [
  { value: "*", label: "All Events (*)" },
  { value: "payment_intent.succeeded", label: "payment_intent.succeeded" },
  { value: "payment_intent.authorized", label: "payment_intent.authorized" },
  { value: "payment_intent.failed", label: "payment_intent.failed" },
  { value: "payment_intent.voided", label: "payment_intent.voided" },
  {
    value: "payment_intent.pending_reconciliation",
    label: "payment_intent.pending_reconciliation",
  },
  { value: "refund.succeeded", label: "refund.succeeded" },
  { value: "refund.failed", label: "refund.failed" },
] as const;

export const portalQueryKeys = {
  authMe: ["auth-me"] as const,
  overview: ["portal-overview"] as const,
  payments: (filters: PortalPaymentsFilters) =>
    ["portal-payments", filters] as const,
  payment: (id: string) => ["portal-payment", id] as const,
  balances: ["portal-balances"] as const,
  ledger: (pagination: { limit: number; offset: number }) =>
    ["portal-ledger", pagination] as const,
  apiKeys: ["portal-api-keys"] as const,
  webhookEndpoints: ["portal-webhook-endpoints"] as const,
  webhookDeliveries: ["portal-webhook-deliveries"] as const,
  settings: ["portal-settings"] as const,
};

export interface PortalPaymentsFilters {
  status?: string;
  currency?: string;
  provider_id?: string;
  search?: string;
  limit: number;
  offset: number;
}

export async function fetchPortalOverview(): Promise<PortalOverviewResponse> {
  return apiFetch<PortalOverviewResponse>("/v1/portal/overview", {
    method: "GET",
  });
}

export async function fetchPortalPayments(
  filters: PortalPaymentsFilters
): Promise<PaymentIntentListResponse> {
  const params = new URLSearchParams();
  if (filters.status && filters.status !== "ALL") {
    params.set("status", filters.status);
  }
  if (filters.currency && filters.currency !== "ALL") {
    params.set("currency", filters.currency);
  }
  if (filters.provider_id && filters.provider_id !== "ALL") {
    params.set("provider_id", filters.provider_id);
  }
  if (filters.search && filters.search.trim().length > 0) {
    params.set("search", filters.search.trim());
  }
  params.set("limit", String(filters.limit));
  params.set("offset", String(filters.offset));

  return apiFetch<PaymentIntentListResponse>(
    `/v1/portal/payments?${params.toString()}`,
    { method: "GET" }
  );
}

export async function fetchPortalPayment(id: string): Promise<PaymentIntent> {
  return apiFetch<PaymentIntent>(`/v1/portal/payments/${id}`, {
    method: "GET",
  });
}

export async function capturePortalPayment(
  id: string,
  payload: CapturePaymentIntentRequest,
  idempotencyKey: string
): Promise<PaymentIntent> {
  return apiFetch<PaymentIntent>(`/v1/portal/payments/${id}/capture`, {
    method: "POST",
    body: payload,
    idempotencyKey,
  });
}

export async function voidPortalPayment(
  id: string,
  payload: VoidPaymentIntentRequest,
  idempotencyKey: string
): Promise<PaymentIntent> {
  return apiFetch<PaymentIntent>(`/v1/portal/payments/${id}/void`, {
    method: "POST",
    body: payload,
    idempotencyKey,
  });
}

export async function createPortalRefund(
  payload: CreateRefundRequest,
  idempotencyKey: string
): Promise<RefundResponse> {
  return apiFetch<RefundResponse>("/v1/portal/refunds", {
    method: "POST",
    body: payload,
    idempotencyKey,
  });
}

export async function fetchPortalBalances(): Promise<MerchantBalance[]> {
  return apiFetch<MerchantBalance[]>("/v1/portal/balances", {
    method: "GET",
  });
}

export async function fetchPortalLedgerEntries(
  limit: number,
  offset: number
): Promise<MerchantLedgerEntry[]> {
  const params = new URLSearchParams({
    limit: String(limit),
    offset: String(offset),
  });
  return apiFetch<MerchantLedgerEntry[]>(
    `/v1/portal/ledger/entries?${params.toString()}`,
    { method: "GET" }
  );
}

export async function downloadPortalLedgerCsv(): Promise<void> {
  const url = `${API_BASE_URL.replace(/\/$/, "")}/v1/portal/ledger/export.csv`;
  const response = await fetch(url, {
    method: "GET",
    credentials: "include",
  });

  if (!response.ok) {
    throw new Error(`CSV export failed with status ${response.status}`);
  }

  const csvText = await response.text();
  const blob = new Blob([csvText], { type: "text/csv;charset=utf-8;" });
  const objectUrl = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = objectUrl;
  link.download = "aegispay-ledger.csv";
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  URL.revokeObjectURL(objectUrl);
}

export async function fetchPortalApiKeys(): Promise<ApiKeySummary[]> {
  return apiFetch<ApiKeySummary[]>("/v1/portal/api-keys", { method: "GET" });
}

export async function createPortalApiKey(payload: {
  name: string;
}): Promise<CreatedApiKeyResponse> {
  return apiFetch<CreatedApiKeyResponse>("/v1/portal/api-keys", {
    method: "POST",
    body: payload,
  });
}

export async function revokePortalApiKey(id: string): Promise<void> {
  await apiFetch<void>(`/v1/portal/api-keys/${id}`, {
    method: "DELETE",
  });
}

export async function fetchPortalWebhookEndpoints(): Promise<
  WebhookEndpoint[]
> {
  return apiFetch<WebhookEndpoint[]>("/v1/portal/webhooks/endpoints", {
    method: "GET",
  });
}

export async function createPortalWebhookEndpoint(payload: {
  url: string;
  enabled_events?: string[];
}): Promise<CreatedWebhookEndpointResponse> {
  return apiFetch<CreatedWebhookEndpointResponse>(
    "/v1/portal/webhooks/endpoints",
    {
      method: "POST",
      body: payload,
    }
  );
}

export async function togglePortalWebhookEndpoint(
  id: string,
  is_active: boolean
): Promise<WebhookEndpoint> {
  return apiFetch<WebhookEndpoint>(`/v1/portal/webhooks/endpoints/${id}`, {
    method: "PATCH",
    body: { is_active },
  });
}

export async function fetchPortalWebhookDeliveries(): Promise<
  WebhookDelivery[]
> {
  return apiFetch<WebhookDelivery[]>(
    "/v1/portal/webhooks/deliveries?limit=100&offset=0",
    { method: "GET" }
  );
}

export async function replayPortalWebhookDelivery(
  id: string
): Promise<WebhookReplayResponse> {
  return apiFetch<WebhookReplayResponse>(
    `/v1/portal/webhooks/deliveries/${id}/replay`,
    { method: "POST" }
  );
}

export async function fetchPortalSettings(): Promise<MerchantSettings> {
  return apiFetch<MerchantSettings>("/v1/portal/settings", { method: "GET" });
}

export async function updatePortalSettings(payload: {
  auto_failover_enabled: boolean;
}): Promise<MerchantSettings> {
  return apiFetch<MerchantSettings>("/v1/portal/settings", {
    method: "PATCH",
    body: payload,
  });
}

export async function createPortalSandboxCheckout(
  payload: SandboxCheckoutRequest,
  idempotencyKey: string
): Promise<CreatePaymentIntentResponse> {
  return apiFetch<CreatePaymentIntentResponse>("/v1/portal/sandbox/checkout", {
    method: "POST",
    body: payload,
    idempotencyKey,
  });
}

/**
 * Converts integer minor units into an editable major-unit decimal string
 * using pure BigInt arithmetic (zero floating-point operations).
 */
export function formatMinorToEditableDecimal(
  amountMinor: number | bigint,
  currency: string
): string {
  const minor =
    typeof amountMinor === "bigint" ? amountMinor : BigInt(Math.trunc(amountMinor));
  const meta = getCurrencyMetadata(currency);
  const isNegative = minor < 0n;
  const absMinor = isNegative ? -minor : minor;

  if (meta.exponent === 0) {
    return `${isNegative ? "-" : ""}${absMinor.toString()}`;
  }

  const divisor = 10n ** BigInt(meta.exponent);
  const whole = absMinor / divisor;
  const frac = (absMinor % divisor).toString().padStart(meta.exponent, "0");
  return `${isNegative ? "-" : ""}${whole.toString()}.${frac}`;
}

export function formatTimestamp(iso: string | null | undefined): string {
  if (!iso) {
    return "—";
  }
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  return new Intl.DateTimeFormat("en-US", {
    month: "short",
    day: "2-digit",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).format(date);
}

export function formatBpsAsPercentage(bps: number): string {
  const whole = Math.trunc(bps / 100);
  const frac = Math.abs(bps % 100)
    .toString()
    .padStart(2, "0");
  return `${whole}.${frac}%`;
}
