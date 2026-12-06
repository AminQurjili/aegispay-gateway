import type { CircuitState, MerchantSettings } from "@/lib/types";

export function formatTimestamp(iso: string | null | undefined): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return new Intl.DateTimeFormat("en-US", {
    year: "numeric",
    month: "short",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
    timeZoneName: "short",
  }).format(date);
}

export function formatDurationSeconds(totalSeconds: number): string {
  const safe = Math.max(0, Math.trunc(totalSeconds));
  const days = Math.floor(safe / 86400);
  const hours = Math.floor((safe % 86400) / 3600);
  const minutes = Math.floor((safe % 3600) / 60);
  const seconds = safe % 60;

  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  if (minutes > 0) return `${minutes}m ${seconds}s`;
  return `${seconds}s`;
}

export function slugifyMerchantName(name: string): string {
  return name
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
}

export function parseNonNegativeInt(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isSafeInteger(parsed) || parsed < 0) return null;
  return parsed;
}

export function parsePositiveInt(raw: string): number | null {
  const parsed = parseNonNegativeInt(raw);
  if (parsed === null || parsed <= 0) return null;
  return parsed;
}

export interface StatusStyle {
  label: string;
  badgeClass: string;
  dotClass: string;
  pulse?: boolean;
}

export function getCircuitStateStyle(state: CircuitState): StatusStyle {
  switch (state) {
    case "CLOSED":
      return {
        label: "CLOSED",
        badgeClass:
          "bg-emerald-500/12 text-emerald-400 border-emerald-500/30",
        dotClass: "bg-emerald-400",
      };
    case "OPEN":
      return {
        label: "OPEN",
        badgeClass: "bg-rose-500/15 text-rose-400 border-rose-500/35",
        dotClass: "bg-rose-400",
        pulse: true,
      };
    case "HALF_OPEN":
      return {
        label: "HALF_OPEN",
        badgeClass: "bg-amber-500/15 text-amber-400 border-amber-500/35",
        dotClass: "bg-amber-400",
        pulse: true,
      };
  }
}

export function getMerchantStatusStyle(
  status: MerchantSettings["status"]
): StatusStyle {
  switch (status) {
    case "ACTIVE":
      return {
        label: "ACTIVE",
        badgeClass:
          "bg-emerald-500/12 text-emerald-600 dark:text-emerald-400 border-emerald-500/30",
        dotClass: "bg-emerald-500",
      };
    case "SUSPENDED":
      return {
        label: "SUSPENDED",
        badgeClass:
          "bg-rose-500/15 text-rose-600 dark:text-rose-400 border-rose-500/35",
        dotClass: "bg-rose-500",
      };
    case "ONBOARDING":
      return {
        label: "ONBOARDING",
        badgeClass:
          "bg-amber-500/15 text-amber-600 dark:text-amber-400 border-amber-500/35",
        dotClass: "bg-amber-500",
      };
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
