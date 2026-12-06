import { describe, expect, it } from "vitest";
import nextConfig from "../next.config";

describe("TC-03: Hardened Security & PCI Checkout CSP Headers", () => {
  it("configures standalone output", () => {
    expect(nextConfig.output).toBe("standalone");
    expect(nextConfig.poweredByHeader).toBe(false);
  });

  it("enforces strict PCI DSS Content-Security-Policy on /pay/:path*", async () => {
    expect(typeof nextConfig.headers).toBe("function");
    const rules = await nextConfig.headers?.();
    expect(rules).toBeDefined();

    const globalRule = rules?.find((rule) => rule.source === "/(.*)");
    expect(globalRule).toBeDefined();
    expect(
      globalRule?.headers.find((h) => h.key === "X-Content-Type-Options")?.value
    ).toBe("nosniff");
    expect(
      globalRule?.headers.find((h) => h.key === "X-Frame-Options")?.value
    ).toBe("DENY");

    const checkoutRule = rules?.find((rule) => rule.source === "/pay/:path*");
    expect(checkoutRule).toBeDefined();

    const csp = checkoutRule?.headers.find(
      (h) => h.key === "Content-Security-Policy"
    )?.value;
    expect(csp).toBeDefined();
    expect(csp).toContain("script-src 'self'");
    expect(csp).not.toContain("script-src 'self' 'unsafe-inline'");
    expect(csp).toContain("object-src 'none'");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toContain("base-uri 'self'");
    expect(csp).toContain("http://localhost:8080");
    expect(csp).toContain("http://localhost:8081");
    expect(csp).toContain("http://127.0.0.1:8080");
    expect(csp).toContain("http://127.0.0.1:8081");
  });
});
