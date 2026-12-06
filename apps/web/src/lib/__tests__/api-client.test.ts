import { afterEach, describe, expect, it, vi } from "vitest";
import { GET as getHealth } from "@/app/api/health/route";
import { ApiError, apiFetch } from "@/lib/api-client";

describe("apiFetch & Health Route", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("injects Idempotency-Key and credentials: include on POST mutations", async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      })
    );
    vi.stubGlobal("fetch", fetchMock);

    const result = await apiFetch<{ ok: boolean }>("/v1/payment_intents", {
      method: "POST",
      body: { amount_minor: 1000, currency: "USD" },
    });

    expect(result).toEqual({ ok: true });
    expect(fetchMock).toHaveBeenCalledTimes(1);

    const [, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(init.credentials).toBe("include");
    const headers = init.headers as Headers;
    expect(headers.get("Idempotency-Key")).toBeTruthy();
    expect(headers.get("Content-Type")).toBe("application/json");
  });

  it("parses RFC 9457 error responses into ApiError", async () => {
    const problem = {
      type: "https://aegispay.dev/errors/idempotency-conflict",
      title: "Idempotency Conflict",
      status: 409,
      detail: "A request with this Idempotency-Key is already in flight.",
      request_id: "req_123",
      code: "IDEMPOTENCY_IN_FLIGHT",
    };

    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        new Response(JSON.stringify(problem), {
          status: 409,
          headers: { "Content-Type": "application/problem+json" },
        })
      )
    );

    await expect(
      apiFetch("/v1/payment_intents", { method: "POST", body: {} })
    ).rejects.toMatchObject({
      name: "ApiError",
      status: 409,
      requestId: "req_123",
      code: "IDEMPOTENCY_IN_FLIGHT",
      message: "A request with this Idempotency-Key is already in flight.",
    } satisfies Partial<ApiError>);
  });

  it("returns 200 ok from /api/health", async () => {
    const res = getHealth();
    expect(res.status).toBe(200);
    const body = (await res.json()) as { status: string; service: string };
    expect(body).toEqual({ status: "ok", service: "aegispay-web" });
  });
});
