import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { MoneyDisplay } from "@/components/money/money-display";
import { formatMinorUnits, parseMajorToMinor } from "@/lib/money";

describe("TC-01: Money Formatting Accuracy (Integer-Only Minor Units)", () => {
  it("formats USD, EUR, GBP, AED, KWD, and JPY accurately without floats", () => {
    expect(formatMinorUnits(10000, "USD")).toBe("$100.00");
    expect(formatMinorUnits(1, "USD")).toBe("$0.01");
    expect(formatMinorUnits(0, "USD")).toBe("$0.00");
    expect(formatMinorUnits(1234567, "USD")).toBe("$12,345.67");

    expect(formatMinorUnits(2550, "EUR")).toBe("€25.50");
    expect(formatMinorUnits(999, "GBP")).toBe("£9.99");
    expect(formatMinorUnits(5000, "AED")).toBe("AED 50.00");

    expect(formatMinorUnits(1250, "KWD")).toBe("KWD 1.250");
    expect(formatMinorUnits(5, "KWD")).toBe("KWD 0.005");

    expect(formatMinorUnits(500, "JPY")).toBe("¥500");
    expect(formatMinorUnits(125000, "JPY")).toBe("¥125,000");
  });

  it("formats negative signed ledger legs and explicit positive signs accurately", () => {
    expect(formatMinorUnits(-10000, "USD")).toBe("-$100.00");
    expect(formatMinorUnits(-1, "USD")).toBe("-$0.01");
    expect(formatMinorUnits(-1250, "KWD")).toBe("-KWD 1.250");
    expect(formatMinorUnits(-500, "JPY")).toBe("-¥500");

    expect(formatMinorUnits(10000, "USD", { showSign: true })).toBe("+$100.00");
    expect(formatMinorUnits(0, "USD", { showSign: true })).toBe("$0.00");
    expect(formatMinorUnits(-250, "USD", { showSign: true })).toBe("-$2.50");
  });

  it("preserves exact precision beyond Number.MAX_SAFE_INTEGER using BigInt", () => {
    expect(formatMinorUnits(900719925474099312n, "USD")).toBe(
      "$9,007,199,254,740,993.12"
    );
  });

  it("rejects non-integer amounts", () => {
    expect(() => formatMinorUnits(10.5, "USD")).toThrow(RangeError);
    expect(() => formatMinorUnits(Number.NaN, "USD")).toThrow(RangeError);
  });

  it("parses major decimal strings into minor BigInt units without float rounding", () => {
    expect(parseMajorToMinor("100.00", "USD")).toBe(10000n);
    expect(parseMajorToMinor("0.1", "USD")).toBe(10n);
    expect(parseMajorToMinor("19.99", "USD")).toBe(1999n);
    expect(parseMajorToMinor("1.250", "KWD")).toBe(1250n);
    expect(parseMajorToMinor("500", "JPY")).toBe(500n);
    expect(parseMajorToMinor("10.123", "USD")).toBeNull();
    expect(parseMajorToMinor("abc", "USD")).toBeNull();
  });

  it("renders MoneyDisplay with font-mono and tabular-nums", () => {
    render(<MoneyDisplay amountMinor={10000} currency="USD" />);
    const el = screen.getByText("$100.00");
    expect(el).toHaveClass("font-mono", "tabular-nums");
  });
});
