import type {
  Rfc9457Problem,
  VaultTokenizeRequest,
  VaultTokenizeResponse,
} from "@/lib/types";

export const API_BASE_URL =
  process.env.NEXT_PUBLIC_API_URL ?? "http://localhost:8080";

export const VAULT_PROXY_URL =
  process.env.NEXT_PUBLIC_VAULT_PROXY_URL ?? "http://localhost:8081";

const MUTATING_METHODS = new Set(["POST", "PUT", "PATCH", "DELETE"]);

export class ApiError extends Error {
  public readonly status: number;
  public readonly problem: Rfc9457Problem;
  public readonly requestId?: string;
  public readonly code?: string;

  constructor(problem: Rfc9457Problem) {
    super(problem.detail || problem.title || `HTTP ${problem.status}`);
    this.name = "ApiError";
    this.status = problem.status;
    this.problem = problem;
    this.requestId = problem.request_id;
    this.code = problem.code;
  }
}

export function generateIdempotencyKey(): string {
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.randomUUID === "function"
  ) {
    return crypto.randomUUID();
  }
  return `idem_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 12)}`;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

async function parseErrorResponse(response: Response): Promise<ApiError> {
  const fallback: Rfc9457Problem = {
    type: "about:blank",
    title: response.statusText || "Request failed",
    status: response.status,
    detail: `Request failed with status ${response.status}`,
  };

  try {
    const contentType = response.headers.get("content-type") ?? "";
    if (
      contentType.includes("application/json") ||
      contentType.includes("application/problem+json")
    ) {
      const parsed: unknown = await response.json();
      if (isRecord(parsed)) {
        const problem: Rfc9457Problem = {
          type: typeof parsed.type === "string" ? parsed.type : fallback.type,
          title:
            typeof parsed.title === "string" ? parsed.title : fallback.title,
          status:
            typeof parsed.status === "number" ? parsed.status : response.status,
          detail:
            typeof parsed.detail === "string"
              ? parsed.detail
              : typeof parsed.message === "string"
                ? parsed.message
                : fallback.detail,
          instance:
            typeof parsed.instance === "string" ? parsed.instance : undefined,
          request_id:
            typeof parsed.request_id === "string"
              ? parsed.request_id
              : undefined,
          code: typeof parsed.code === "string" ? parsed.code : undefined,
        };
        return new ApiError(problem);
      }
    } else {
      const text = await response.text();
      if (text.trim().length > 0) {
        return new ApiError({
          ...fallback,
          detail: text.slice(0, 300),
        });
      }
    }
  } catch {
    return new ApiError(fallback);
  }

  return new ApiError(fallback);
}

export interface ApiFetchOptions extends Omit<RequestInit, "body"> {
  body?: unknown;
  idempotencyKey?: string;
  skipIdempotency?: boolean;
  baseUrl?: string;
}

export async function apiFetch<T>(
  path: string,
  options: ApiFetchOptions = {}
): Promise<T> {
  const {
    body,
    idempotencyKey,
    skipIdempotency = false,
    baseUrl = API_BASE_URL,
    headers: initHeaders,
    method: rawMethod,
    ...rest
  } = options;

  const method = (rawMethod ?? (body !== undefined ? "POST" : "GET")).toUpperCase();
  const headers = new Headers(initHeaders);

  if (body !== undefined && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }

  if (
    MUTATING_METHODS.has(method) &&
    !skipIdempotency &&
    !headers.has("Idempotency-Key")
  ) {
    headers.set("Idempotency-Key", idempotencyKey ?? generateIdempotencyKey());
  }

  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  const url = `${baseUrl.replace(/\/$/, "")}${normalizedPath}`;

  const response = await fetch(url, {
    ...rest,
    method,
    headers,
    credentials: "include",
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });

  if (!response.ok) {
    throw await parseErrorResponse(response);
  }

  if (response.status === 204) {
    return undefined as T;
  }

  const contentType = response.headers.get("content-type") ?? "";
  if (contentType.includes("application/json")) {
    return (await response.json()) as T;
  }

  return (await response.text()) as T;
}

/**
 * Posts raw card details directly to the isolated Vault Proxy boundary (never to Core API).
 */
export async function vaultTokenize(
  payload: VaultTokenizeRequest
): Promise<VaultTokenizeResponse> {
  const url = `${VAULT_PROXY_URL.replace(/\/$/, "")}/vault/v1/tokens`;
  const response = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
    },
    body: JSON.stringify(payload),
  });

  if (!response.ok) {
    throw await parseErrorResponse(response);
  }

  return (await response.json()) as VaultTokenizeResponse;
}
