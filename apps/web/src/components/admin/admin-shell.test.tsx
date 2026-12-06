import { render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "@/lib/api-client";
import type { AuthUser } from "@/lib/types";
import { AdminShell } from "@/components/admin/admin-shell";
import { TrialBalancePill } from "@/components/admin/trial-balance-pill";

const replaceMock = vi.fn();

vi.mock("next/navigation", () => ({
  usePathname: () => "/admin",
  useRouter: () => ({ replace: replaceMock }),
}));

vi.mock("next-themes", () => ({
  useTheme: () => ({
    theme: "dark",
    resolvedTheme: "dark",
    setTheme: vi.fn(),
  }),
}));

const getCurrentUserMock = vi.fn<() => Promise<AuthUser>>();
const logoutSessionMock = vi.fn<() => Promise<void>>();

vi.mock("@/lib/auth", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/auth")>();
  return {
    ...actual,
    getCurrentUser: () => getCurrentUserMock(),
    logoutSession: () => logoutSessionMock(),
  };
});

const apiFetchMock = vi.fn<(path: string) => Promise<unknown>>();

vi.mock("@/lib/api-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api-client")>();
  return {
    ...actual,
    apiFetch: (path: string) => apiFetchMock(path),
  };
});

function renderWithQueryClient(ui: React.ReactElement) {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  });
  return render(
    <QueryClientProvider client={client}>{ui}</QueryClientProvider>
  );
}

describe("AdminShell RBAC & TrialBalancePill", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("blocks non-admin Merchant user with 403 Forbidden and makes zero admin API fetches", async () => {
    getCurrentUserMock.mockResolvedValue({
      user_id: "usr_merch_1",
      id: "usr_merch_1",
      email: "merchant@acme.local",
      role: "MERCHANT_OWNER",
      merchant_id: "mrc_1",
      merchant_name: "Acme",
    });

    renderWithQueryClient(
      <AdminShell>
        <div data-testid="secret-admin-content">Sensitive Ops</div>
      </AdminShell>
    );

    const forbidden = await screen.findByTestId("admin-forbidden");
    expect(forbidden).toHaveTextContent("Internal Operations Access Required");
    expect(forbidden).toHaveTextContent("merchant@acme.local");
    expect(screen.queryByTestId("secret-admin-content")).not.toBeInTheDocument();
    expect(apiFetchMock).not.toHaveBeenCalled();
  });

  it("redirects unauthenticated 401 users to /login", async () => {
    getCurrentUserMock.mockRejectedValue(
      new ApiError({
        type: "about:blank",
        title: "Unauthorized",
        status: 401,
        detail: "Authentication required",
      })
    );

    renderWithQueryClient(
      <AdminShell>
        <div data-testid="secret-admin-content">Sensitive Ops</div>
      </AdminShell>
    );

    await waitFor(() => {
      expect(replaceMock).toHaveBeenCalledWith("/login");
    });
    expect(screen.queryByTestId("secret-admin-content")).not.toBeInTheDocument();
    expect(apiFetchMock).not.toHaveBeenCalled();
  });

  it("renders privileged session banner and children for SUPER_ADMIN", async () => {
    getCurrentUserMock.mockResolvedValue({
      user_id: "usr_admin_1",
      id: "usr_admin_1",
      email: "ops@aegispay.local",
      role: "SUPER_ADMIN",
      merchant_id: null,
    });
    apiFetchMock.mockResolvedValue({
      global_gmv_minor: 0,
      auth_rate_pct: 100,
      net_margin_minor: 0,
      active_merchants: 1,
      open_recon_count: 0,
      open_circuit_breakers: 0,
      trial_balance_balanced: true,
      trial_balance: [],
      connectors: [],
    });

    renderWithQueryClient(
      <AdminShell>
        <div data-testid="secret-admin-content">Admin Loaded</div>
      </AdminShell>
    );

    const banner = await screen.findByTestId("admin-privileged-banner");
    expect(banner).toHaveTextContent("INTERNAL OPERATIONS • AUDIT LOGGING ACTIVE");
    expect(screen.getByTestId("secret-admin-content")).toBeInTheDocument();
  });

  it("renders TrialBalancePill states accurately", () => {
    const { rerender } = render(<TrialBalancePill isBalanced={true} href="" />);
    expect(screen.getByTestId("trial-balance-pill")).toHaveTextContent(
      "BALANCED • 0.00 VARIANCE"
    );

    rerender(<TrialBalancePill isBalanced={false} href="" />);
    expect(screen.getByTestId("trial-balance-pill")).toHaveTextContent(
      "UNBALANCED • VARIANCE ALERT"
    );
  });
});
