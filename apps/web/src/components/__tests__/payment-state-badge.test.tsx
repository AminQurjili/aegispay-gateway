import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import type { PaymentIntentStatus } from "@/lib/types";

const ALL_CANONICAL_STATES: ReadonlyArray<{
  status: PaymentIntentStatus;
  expectedLabel: string;
  expectedColorToken: string;
}> = [
  { status: "CREATED", expectedLabel: "Created", expectedColorToken: "slate" },
  {
    status: "REQUIRES_ACTION",
    expectedLabel: "3DS Required",
    expectedColorToken: "amber",
  },
  {
    status: "AUTHORIZING",
    expectedLabel: "Processing",
    expectedColorToken: "slate",
  },
  {
    status: "AUTHORIZED",
    expectedLabel: "Authorized",
    expectedColorToken: "sky",
  },
  {
    status: "UNKNOWN_PENDING_RECON",
    expectedLabel: "Pending Recon",
    expectedColorToken: "orange",
  },
  {
    status: "CAPTURED",
    expectedLabel: "Captured",
    expectedColorToken: "emerald",
  },
  {
    status: "PARTIALLY_CAPTURED",
    expectedLabel: "Partially Captured",
    expectedColorToken: "emerald",
  },
  { status: "VOIDED", expectedLabel: "Voided", expectedColorToken: "zinc" },
  {
    status: "PARTIALLY_REFUNDED",
    expectedLabel: "Partially Refunded",
    expectedColorToken: "violet",
  },
  {
    status: "REFUNDED",
    expectedLabel: "Refunded",
    expectedColorToken: "violet",
  },
  { status: "FAILED", expectedLabel: "Declined", expectedColorToken: "rose" },
];

describe("TC-02: Canonical PaymentStateBadge Completeness", () => {
  it("renders all 11 canonical payment states with accessible labels and semantic tokens", () => {
    expect(ALL_CANONICAL_STATES).toHaveLength(11);

    for (const item of ALL_CANONICAL_STATES) {
      const { unmount } = render(<PaymentStateBadge status={item.status} />);
      const badge = screen.getByLabelText(`Payment status: ${item.expectedLabel}`);
      expect(badge).toHaveAttribute("data-status", item.status);
      expect(badge).toHaveTextContent(item.expectedLabel);
      expect(badge.className).toContain(item.expectedColorToken);
      unmount();
    }
  });
});
