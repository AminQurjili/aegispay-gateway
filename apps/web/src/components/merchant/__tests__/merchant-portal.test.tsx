import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach } from "vitest";
import { AttemptFailoverTrace } from "@/components/merchant/attempt-failover-trace";
import { CapturePaymentDialog } from "@/components/merchant/payment-action-dialogs";
import {
  formatBpsAsPercentage,
  formatMinorToEditableDecimal,
} from "@/components/merchant/portal-api";
import type { PaymentAttempt, PaymentIntent } from "@/lib/types";

describe("Merchant Portal Pure Money & Fee Helpers", () => {
  it("converts integer minor units to editable decimals across ISO 4217 exponents without floats", () => {
    expect(formatMinorToEditableDecimal(2500, "USD")).toBe("25.00");
    expect(formatMinorToEditableDecimal(105, "USD")).toBe("1.05");
    expect(formatMinorToEditableDecimal(1500, "JPY")).toBe("1500");
    expect(formatMinorToEditableDecimal(1250, "KWD")).toBe("1.250");
    expect(formatBpsAsPercentage(250)).toBe("2.50%");
    expect(formatBpsAsPercentage(75)).toBe("0.75%");
  });
});

describe("TC-02: AttemptFailoverTrace Visualization", () => {
  it("renders soft decline on pop_sim_primary followed by automatic failover to pop_sim_backup", () => {
    const attempts: PaymentAttempt[] = [
      {
        id: "att_1",
        payment_intent_id: "pi_1",
        attempt_number: 1,
        provider_id: "pop_sim_primary",
        pop_name: "pop_sim_primary",
        status: "SOFT_DECLINED",
        pop_reference: null,
        auth_code: null,
        canonical_decline_code: "ISSUER_UNAVAILABLE",
        raw_provider_code: "IssuerUnavailable",
        latency_ms: 142,
        created_at: "2026-12-06T12:00:00Z",
        updated_at: "2026-12-06T12:00:00Z",
      },
      {
        id: "att_2",
        payment_intent_id: "pi_1",
        attempt_number: 2,
        provider_id: "pop_sim_backup",
        pop_name: "pop_sim_backup",
        status: "CAPTURED",
        pop_reference: "popref_999",
        auth_code: "APPR02",
        canonical_decline_code: null,
        raw_provider_code: null,
        latency_ms: 98,
        created_at: "2026-12-06T12:00:01Z",
        updated_at: "2026-12-06T12:00:01Z",
      },
    ];

    render(<AttemptFailoverTrace attempts={attempts} />);

    expect(screen.getByTestId("attempt-row-1")).toHaveTextContent(
      "pop_sim_primary"
    );
    expect(screen.getByTestId("attempt-row-1")).toHaveTextContent(
      "Soft Declined"
    );
    expect(screen.getByTestId("attempt-row-1")).toHaveTextContent(
      "IssuerUnavailable"
    );
    expect(screen.getByTestId("attempt-row-1")).toHaveTextContent("142ms");

    expect(screen.getByTestId("automatic-failover-indicator")).toHaveTextContent(
      "Automatic Failover triggered (pop_sim_primary → pop_sim_backup)"
    );

    expect(screen.getByTestId("attempt-row-2")).toHaveTextContent(
      "pop_sim_backup"
    );
    expect(screen.getByTestId("attempt-row-2")).toHaveTextContent("Captured");
    expect(screen.getByTestId("attempt-row-2")).toHaveTextContent("98ms");
    expect(screen.getByTestId("attempt-row-2")).toHaveTextContent("APPR02");
  });
});

describe("Authoritative Capture Dialog with Idempotency-Key", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it("submits integer minor units with Idempotency-Key and waits for server response", async () => {
    const intent: PaymentIntent = {
      id: "11111111-1111-1111-1111-111111111111",
      merchant_id: "22222222-2222-2222-2222-222222222222",
      amount_minor: 5000,
      authorized_minor: 5000,
      captured_minor: 0,
      refunded_minor: 0,
      currency: "USD",
      capture_method: "MANUAL",
      status: "AUTHORIZED",
      card: null,
      customer_email: "buyer@example.com",
      description: "Test capture",
      metadata: {},
      next_action: null,
      failure_code: null,
      failure_message: null,
      version: 1,
      expires_at: "2026-12-07T12:00:00Z",
      created_at: "2026-12-06T12:00:00Z",
      updated_at: "2026-12-06T12:00:00Z",
    };

    const fetchMock = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({ ...intent, status: "CAPTURED", captured_minor: 5000 }),
        {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }
      )
    );
    vi.stubGlobal("fetch", fetchMock);

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    const onOpenChange = vi.fn();

    render(
      <QueryClientProvider client={queryClient}>
        <CapturePaymentDialog
          intent={intent}
          open={true}
          onOpenChange={onOpenChange}
        />
      </QueryClientProvider>
    );

    const input = screen.getByTestId("capture-amount-input") as HTMLInputElement;
    expect(input.value).toBe("50.00");

    fireEvent.click(screen.getByTestId("confirm-capture-btn"));

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledTimes(1);
    });

    const call = fetchMock.mock.calls[0];
    expect(call?.[0]).toContain(
      `/v1/portal/payments/${intent.id}/capture`
    );
    const requestInit = call?.[1] as RequestInit;
    const headers = requestInit.headers as Headers;
    expect(headers.get("Idempotency-Key")).toBeTruthy();
    expect(requestInit.body).toBe(JSON.stringify({ amount_minor: 5000 }));
    await waitFor(() => {
      expect(onOpenChange).toHaveBeenCalledWith(false);
    });
  });
});
