import { expect, test, type Page } from "@playwright/test";

const API_URL = process.env.NEXT_PUBLIC_API_URL ?? "http://localhost:8080";
const POP_SIM_URL = process.env.NEXT_PUBLIC_POP_SIM_URL ?? "http://localhost:8095";

async function createSandboxCheckoutAndOpen(
  page: Page,
  amountMajor = "42.00"
): Promise<string> {
  await page.goto("/sandbox");
  const amountInput = page.getByTestId("sandbox-amount-input");
  await amountInput.fill(amountMajor);
  await page.getByTestId("sandbox-create-button").click();

  await expect(page.getByTestId("sandbox-result-card")).toBeVisible();
  const intentId = (await page.getByTestId("sandbox-intent-id").innerText()).trim();
  expect(intentId.length).toBeGreaterThan(10);

  await page.getByTestId("open-hosted-checkout").click();
  await page.waitForURL(new RegExp(`/pay/${intentId}`));
  await expect(page.getByTestId("checkout-intent-id")).toContainText(intentId);
  return intentId;
}

async function fillMagicCard(
  page: Page,
  shortId: "approve" | "failover" | "insufficient" | "fraud" | "3ds2" | "timeout"
): Promise<void> {
  const toggle = page.getByTestId("sandbox-cards-drawer-toggle");
  const expanded = await toggle.getAttribute("aria-expanded");
  if (expanded !== "true") {
    await toggle.click();
  }
  await page.getByTestId(`fill-magic-card-${shortId}`).click();
}

test.describe("AegisPay V1 End-to-End Acceptance Suite", () => {
  test("1. Public pages render with HTTP 200 and zero console/page errors", async ({
    page,
  }) => {
    const errors: string[] = [];
    page.on("pageerror", (err) => errors.push(`pageerror: ${err.message}`));
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        errors.push(`console.error: ${msg.text()}`);
      }
    });

    for (const route of ["/", "/sandbox", "/docs", "/status", "/security", "/login"]) {
      const resp = await page.goto(route);
      expect(resp?.status(), `GET ${route} status`).toBe(200);
      await page.waitForLoadState("networkidle");
    }

    await page.goto("/");
    await expect(page.getByTestId("live-pipeline-visualizer")).toBeVisible();
    await page.goto("/status");
    await expect(page.getByTestId("status-components-grid")).toBeVisible();
    await page.goto("/docs");
    await expect(page.getByTestId("openapi-explorer")).toBeVisible();

    expect(errors, `Unexpected console/page errors: ${errors.join(" | ")}`).toEqual([]);
  });

  test("2. Sandbox -> Hosted Checkout Approve (4242...) enforces Zero-PAN Core API boundary", async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    page.on("pageerror", (err) => consoleErrors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        consoleErrors.push(msg.text());
      }
    });

    const confirmBodies: string[] = [];
    let vaultCalled = false;

    page.on("request", (req) => {
      if (req.url().includes("/vault/v1/tokens") && req.method() === "POST") {
        vaultCalled = true;
      }
      if (req.url().includes("/confirm") && req.method() === "POST") {
        confirmBodies.push(req.postData() ?? "");
      }
    });

    const intentId = await createSandboxCheckoutAndOpen(page, "42.00");
    await fillMagicCard(page, "approve");
    await page.getByTestId("checkout-pay-button").click();

    await expect(page.getByTestId("payment-receipt")).toBeVisible();
    await expect(page.getByTestId("receipt-intent-id")).toContainText(intentId);
    await expect(page.getByTestId("receipt-auth-code")).toContainText("APPR01");

    expect(vaultCalled).toBe(true);
    expect(confirmBodies.length).toBeGreaterThanOrEqual(1);
    for (const body of confirmBodies) {
      expect(body).toContain("tok_");
      expect(body).not.toContain("4242424242424242");
      const parsed = JSON.parse(body) as Record<string, unknown>;
      expect(parsed.pan).toBeUndefined();
      expect(parsed.cvv).toBeUndefined();
      expect(parsed.cvc).toBeUndefined();
    }
    expect(
      consoleErrors,
      `Hosted checkout console/page errors: ${consoleErrors.join(" | ")}`
    ).toEqual([]);
  });

  test("3. Soft-Decline Failover (4000...0119) -> Portal Attempt Trace -> Signed Webhook Sink", async ({
    page,
    request,
  }) => {
    const intentId = await createSandboxCheckoutAndOpen(page, "55.00");
    await fillMagicCard(page, "failover");
    await page.getByTestId("checkout-pay-button").click();

    await expect(page.getByTestId("payment-receipt")).toBeVisible();

    // Verify signed webhook delivery at pop-simulator webhook sink
    await expect
      .poll(
        async () => {
          const res = await request.get(`${POP_SIM_URL}/sim/webhook-sink`);
          if (!res.ok()) return false;
          const text = await res.text();
          return text.includes(intentId) && text.includes("x-aegis-signature");
        },
        { timeout: 20_000, intervals: [500, 1000] }
      )
      .toBe(true);

    // Login as Demo Merchant & inspect attempt failover trace
    await page.goto("/login");
    await page.getByTestId("quickfill-merchant").click();
    await page.getByTestId("login-submit").click();
    await page.waitForURL(/\/dashboard/);

    await page.goto(`/dashboard/payments/${intentId}`);
    await expect(page.getByTestId("attempt-failover-trace")).toBeVisible();
    await expect(page.getByTestId("attempt-row-1")).toContainText("pop_sim_primary");
    await expect(page.getByTestId("attempt-row-1")).toContainText(/Soft Declined/i);
    await expect(page.getByTestId("attempt-row-2")).toContainText("pop_sim_backup");
    await expect(page.getByTestId("attempt-row-2")).toContainText(/Captured/i);
    await expect(page.getByTestId("automatic-failover-indicator")).toBeVisible();
  });

  test("4. 3DS2 Challenge Flow (4000...3188) completes with OTP 123456", async ({
    page,
  }) => {
    const intentId = await createSandboxCheckoutAndOpen(page, "33.00");
    await fillMagicCard(page, "3ds2");
    await page.getByTestId("checkout-pay-button").click();

    await expect(page.getByTestId("threeds-modal")).toBeVisible();
    await page.getByTestId("threeds-otp-input").fill("123456");
    await page.getByTestId("threeds-submit").click();

    await expect(page.getByTestId("payment-receipt")).toBeVisible();
    await expect(page.getByTestId("receipt-intent-id")).toContainText(intentId);
  });

  test("5. Timeout Card (4000...9995) -> UNKNOWN_PENDING_RECON -> Auto-Resolved Receipt", async ({
    page,
  }) => {
    const intentId = await createSandboxCheckoutAndOpen(page, "28.00");
    await fillMagicCard(page, "timeout");
    await page.getByTestId("checkout-pay-button").click();

    await expect(page.getByTestId("pending-recon-view")).toBeVisible();
    // Background reconciler polls every 2s after 5s min_age_seconds; checkout polls every 1.5s
    await expect(page.getByTestId("payment-receipt")).toBeVisible({
      timeout: 25_000,
    });
    await expect(page.getByTestId("receipt-intent-id")).toContainText(intentId);
  });

  test("6. Merchant Portal: Partial Refund, API Key Show-Once Create & Revoke, and Admin 403 Guard", async ({
    page,
  }) => {
    // Create and pay an intent cleanly to refund
    const intentId = await createSandboxCheckoutAndOpen(page, "60.00");
    await fillMagicCard(page, "approve");
    await page.getByTestId("checkout-pay-button").click();
    await expect(page.getByTestId("payment-receipt")).toBeVisible();

    // Login as Demo Merchant
    await page.goto("/login");
    await page.getByTestId("quickfill-merchant").click();
    await page.getByTestId("login-submit").click();
    await page.waitForURL(/\/dashboard/);

    // Partial refund ($15.00 of $60.00)
    await page.goto(`/dashboard/payments/${intentId}`);
    await page.getByTestId("action-refund-btn").click();
    await expect(page.getByTestId("refund-dialog")).toBeVisible();
    await page.getByTestId("refund-amount-input").fill("15.00");
    await page.getByTestId("refund-reason-input").fill("Playwright partial refund");
    await page.getByTestId("confirm-refund-btn").click();
    await expect(page.getByTestId("refund-dialog")).toBeHidden();
    await expect(page.getByTestId("intent-refunds-table")).toContainText("SUCCEEDED");

    // API Key show-once create, reload check, and revoke
    await page.goto("/dashboard/developers/api-keys");
    await page.getByTestId("create-api-key-btn").click();
    await page.getByTestId("api-key-name-input").fill("Playwright Ephemeral Key");
    await page.getByTestId("submit-create-api-key-btn").click();

    const secretBox = page.getByTestId("api-key-plaintext-box");
    await expect(secretBox).toBeVisible();
    const secretText = (await secretBox.innerText()).trim();
    expect(secretText).toContain("sk_test_");

    await page.getByTestId("close-api-key-secret-btn").click();
    await page.reload();
    await expect(page.getByTestId("api-keys-table")).toContainText("Playwright Ephemeral Key");
    const tableText = await page.getByTestId("api-keys-table").innerText();
    expect(tableText).not.toContain(secretText);

    // Revoke newly created key (find revoke button on the row containing Playwright Ephemeral Key)
    const keyRow = page
      .locator("tr")
      .filter({ hasText: "Playwright Ephemeral Key" })
      .first();
    await keyRow.getByRole("button", { name: /Revoke/i }).click();
    await expect(page.getByTestId("revoke-api-key-dialog")).toBeVisible();
    await page.getByTestId("confirm-revoke-api-key-btn").click();
    await expect(page.getByTestId("revoke-api-key-dialog")).toBeHidden();

    // Merchant attempting /admin must get clean 403 Forbidden screen
    await page.goto("/admin");
    await expect(page.getByTestId("admin-forbidden")).toBeVisible();
  });

  test("7. Back Office Admin: Trial Balance = 0.00 BALANCED and Immutable Audit Logs", async ({
    page,
  }) => {
    await page.goto("/login");
    await page.getByTestId("quickfill-admin").click();
    await page.getByTestId("login-submit").click();
    await page.waitForURL(/\/admin/);

    await expect(page.getByTestId("admin-privileged-banner")).toBeVisible();
    await expect(page.getByTestId("trial-balance-pill")).toContainText("BALANCED");

    await page.goto("/admin/ledger");
    await expect(page.getByTestId("trial-balance-panel")).toBeVisible();
    await page.getByTestId("run-live-verification-btn").click();
    await expect(page.getByTestId("tb-row-USD")).toContainText(/BALANCED/i);

    await page.goto("/admin/audit");
    await expect(page.getByTestId("audit-logs-table")).toBeVisible();
    await expect(page.getByTestId("audit-logs-table")).toContainText("api_key");

    // Verify API health endpoint directly
    const healthRes = await page.request.get(`${API_URL}/healthz`);
    expect(healthRes.status()).toBe(200);
  });
});
