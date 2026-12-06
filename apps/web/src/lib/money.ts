import type { SupportedCurrency } from "@/lib/types";

export interface CurrencyMetadata {
  code: SupportedCurrency;
  symbol: string;
  exponent: number;
  symbolPlacement: "prefix" | "code-prefix";
}

export const CURRENCY_METADATA: Record<SupportedCurrency, CurrencyMetadata> = {
  USD: { code: "USD", symbol: "$", exponent: 2, symbolPlacement: "prefix" },
  EUR: { code: "EUR", symbol: "€", exponent: 2, symbolPlacement: "prefix" },
  GBP: { code: "GBP", symbol: "£", exponent: 2, symbolPlacement: "prefix" },
  AED: { code: "AED", symbol: "AED", exponent: 2, symbolPlacement: "code-prefix" },
  KWD: { code: "KWD", symbol: "KWD", exponent: 3, symbolPlacement: "code-prefix" },
  JPY: { code: "JPY", symbol: "¥", exponent: 0, symbolPlacement: "prefix" },
};

export interface FormatMoneyOptions {
  showSign?: boolean;
  includeCode?: boolean;
}

function addThousandsGrouping(digits: string): string {
  const chunks: string[] = [];
  for (let end = digits.length; end > 0; end -= 3) {
    const start = Math.max(0, end - 3);
    chunks.push(digits.slice(start, end));
  }
  return chunks.reverse().join(",");
}

function toBigIntMinor(amountMinor: number | bigint): bigint {
  if (typeof amountMinor === "bigint") {
    return amountMinor;
  }
  if (!Number.isFinite(amountMinor) || !Number.isInteger(amountMinor)) {
    throw new RangeError(
      `Minor unit amount must be a finite integer, received: ${String(amountMinor)}`
    );
  }
  return BigInt(amountMinor);
}

export function getCurrencyMetadata(currency: string): CurrencyMetadata {
  const upper = currency.toUpperCase() as SupportedCurrency;
  if (Object.prototype.hasOwnProperty.call(CURRENCY_METADATA, upper)) {
    return CURRENCY_METADATA[upper];
  }
  return {
    code: upper,
    symbol: upper,
    exponent: 2,
    symbolPlacement: "code-prefix",
  };
}

/**
 * Formats integer minor units (e.g. cents/fils/yen) into human-readable currency strings
 * using pure BigInt / string arithmetic with zero floating-point math.
 */
export function formatMinorUnits(
  amountMinor: number | bigint,
  currency: string,
  options: FormatMoneyOptions = {}
): string {
  const minor = toBigIntMinor(amountMinor);
  const meta = getCurrencyMetadata(currency);

  const isNegative = minor < 0n;
  const absMinor = isNegative ? -minor : minor;

  const signPrefix = isNegative
    ? "-"
    : options.showSign && minor > 0n
      ? "+"
      : "";

  let numericText: string;
  if (meta.exponent === 0) {
    numericText = addThousandsGrouping(absMinor.toString());
  } else {
    const divisor = 10n ** BigInt(meta.exponent);
    const wholePart = absMinor / divisor;
    const fractionPart = (absMinor % divisor)
      .toString()
      .padStart(meta.exponent, "0");
    numericText = `${addThousandsGrouping(wholePart.toString())}.${fractionPart}`;
  }

  const formattedCore =
    meta.symbolPlacement === "prefix"
      ? `${meta.symbol}${numericText}`
      : `${meta.symbol} ${numericText}`;

  const withSign = `${signPrefix}${formattedCore}`;

  if (options.includeCode && meta.symbolPlacement === "prefix") {
    return `${withSign} ${meta.code}`;
  }
  return withSign;
}

/**
 * Parses a decimal string (e.g. "100.50") into integer minor units using pure string math.
 * Returns null if the string is invalid or has more fractional digits than currency allows.
 */
export function parseMajorToMinor(
  input: string,
  currency: string
): bigint | null {
  const trimmed = input.trim().replaceAll(",", "");
  if (!/^-?\d+(?:\.\d+)?$/.test(trimmed)) {
    return null;
  }

  const isNegative = trimmed.startsWith("-");
  const unsigned = isNegative ? trimmed.slice(1) : trimmed;
  const parts = unsigned.split(".");
  const wholeStr = parts[0] ?? "0";
  const fracStr = parts[1] ?? "";

  const meta = getCurrencyMetadata(currency);
  if (fracStr.length > meta.exponent) {
    return null;
  }

  const paddedFrac = fracStr.padEnd(meta.exponent, "0");
  const combined = `${wholeStr}${paddedFrac}`;
  const minor = BigInt(combined);
  return isNegative ? -minor : minor;
}
