import type { CardBrand } from "@/lib/types";

export function stripDigits(value: string): string {
  return value.replace(/\D/g, "");
}

export function detectCardBrand(panDigits: string): CardBrand {
  if (panDigits.startsWith("4")) {
    return "VISA";
  }

  if (panDigits.length >= 2) {
    const prefix2 = Number.parseInt(panDigits.slice(0, 2), 10);
    if (prefix2 === 34 || prefix2 === 37) {
      return "AMEX";
    }
    if (prefix2 >= 51 && prefix2 <= 55) {
      return "MASTERCARD";
    }
    if (prefix2 === 65) {
      return "DISCOVER";
    }
  }

  if (panDigits.length >= 4) {
    const prefix4 = Number.parseInt(panDigits.slice(0, 4), 10);
    if (prefix4 >= 2221 && prefix4 <= 2720) {
      return "MASTERCARD";
    }
    if (prefix4 === 6011) {
      return "DISCOVER";
    }
  }

  if (panDigits.length >= 3) {
    const prefix3 = Number.parseInt(panDigits.slice(0, 3), 10);
    if (prefix3 >= 644 && prefix3 <= 649) {
      return "DISCOVER";
    }
  }

  return "UNKNOWN";
}

export function validateLuhn(panDigits: string): boolean {
  if (!/^\d{13,19}$/.test(panDigits)) {
    return false;
  }

  let sum = 0;
  let shouldDouble = false;

  for (let i = panDigits.length - 1; i >= 0; i -= 1) {
    const ch = panDigits[i];
    if (ch === undefined) {
      return false;
    }
    let digit = Number.parseInt(ch, 10);
    if (Number.isNaN(digit)) {
      return false;
    }
    if (shouldDouble) {
      digit *= 2;
      if (digit > 9) {
        digit -= 9;
      }
    }
    sum += digit;
    shouldDouble = !shouldDouble;
  }

  return sum % 10 === 0;
}

export function formatPanGroups(panDigits: string, brand: CardBrand): string {
  const maxLen = brand === "AMEX" ? 15 : 19;
  const trimmed = panDigits.slice(0, maxLen);

  if (brand === "AMEX") {
    const part1 = trimmed.slice(0, 4);
    const part2 = trimmed.slice(4, 10);
    const part3 = trimmed.slice(10, 15);
    return [part1, part2, part3].filter((p) => p.length > 0).join(" ");
  }

  const groups: string[] = [];
  for (let i = 0; i < trimmed.length; i += 4) {
    groups.push(trimmed.slice(i, i + 4));
  }
  return groups.join(" ");
}

export function formatExpiryInput(raw: string): string {
  const digits = stripDigits(raw).slice(0, 4);
  if (digits.length === 0) {
    return "";
  }
  if (digits.length <= 2) {
    return digits;
  }
  return `${digits.slice(0, 2)} / ${digits.slice(2)}`;
}

export function parseExpiry(
  formatted: string
): { month: number; year: number } | null {
  const digits = stripDigits(formatted);
  if (digits.length !== 4) {
    return null;
  }
  const month = Number.parseInt(digits.slice(0, 2), 10);
  const yearShort = Number.parseInt(digits.slice(2, 4), 10);
  if (Number.isNaN(month) || Number.isNaN(yearShort)) {
    return null;
  }
  if (month < 1 || month > 12) {
    return null;
  }
  const fullYear = 2000 + yearShort;
  const now = new Date();
  const currentYear = now.getFullYear();
  const currentMonth = now.getMonth() + 1;
  if (fullYear < currentYear || (fullYear === currentYear && month < currentMonth)) {
    return null;
  }
  return { month, year: fullYear };
}

export function getBrandDisplayLabel(brand: CardBrand | string | null): string {
  switch (brand) {
    case "VISA":
      return "Visa";
    case "MASTERCARD":
      return "Mastercard";
    case "AMEX":
      return "American Express";
    case "DISCOVER":
      return "Discover";
    default:
      return "Card";
  }
}
