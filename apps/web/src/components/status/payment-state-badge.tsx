import { Badge } from "@/components/ui/badge";
import type { PaymentIntentStatus } from "@/lib/types";
import { cn } from "@/lib/utils";

type IndicatorKind = "solid" | "pulse" | "ping" | "ring";

interface StateStyleConfig {
  label: string;
  badgeClasses: string;
  dotClasses: string;
  indicator: IndicatorKind;
}

export const PAYMENT_STATE_CONFIG: Record<
  PaymentIntentStatus,
  StateStyleConfig
> = {
  CAPTURED: {
    label: "Captured",
    badgeClasses:
      "bg-emerald-500/12 text-emerald-700 dark:text-emerald-400 border-emerald-500/25",
    dotClasses: "bg-emerald-500",
    indicator: "solid",
  },
  PARTIALLY_CAPTURED: {
    label: "Partially Captured",
    badgeClasses:
      "bg-emerald-500/12 text-emerald-700 dark:text-emerald-400 border-emerald-500/25",
    dotClasses: "bg-emerald-500",
    indicator: "solid",
  },
  AUTHORIZED: {
    label: "Authorized",
    badgeClasses:
      "bg-sky-500/12 text-sky-700 dark:text-sky-400 border-sky-500/25",
    dotClasses: "bg-sky-500",
    indicator: "solid",
  },
  CREATED: {
    label: "Created",
    badgeClasses:
      "bg-slate-500/12 text-slate-700 dark:text-slate-300 border-slate-500/25",
    dotClasses: "bg-slate-500",
    indicator: "pulse",
  },
  AUTHORIZING: {
    label: "Processing",
    badgeClasses:
      "bg-slate-500/12 text-slate-700 dark:text-slate-300 border-slate-500/25",
    dotClasses: "bg-slate-500",
    indicator: "pulse",
  },
  REQUIRES_ACTION: {
    label: "3DS Required",
    badgeClasses:
      "bg-amber-500/12 text-amber-700 dark:text-amber-400 border-amber-500/25",
    dotClasses: "bg-amber-500",
    indicator: "pulse",
  },
  UNKNOWN_PENDING_RECON: {
    label: "Pending Recon",
    badgeClasses:
      "bg-orange-500/15 text-orange-700 dark:text-orange-400 border-orange-500/30",
    dotClasses: "bg-orange-500",
    indicator: "ping",
  },
  PARTIALLY_REFUNDED: {
    label: "Partially Refunded",
    badgeClasses:
      "bg-violet-500/12 text-violet-700 dark:text-violet-400 border-violet-500/25",
    dotClasses: "bg-violet-500",
    indicator: "solid",
  },
  REFUNDED: {
    label: "Refunded",
    badgeClasses:
      "bg-violet-500/12 text-violet-700 dark:text-violet-400 border-violet-500/25",
    dotClasses: "bg-violet-500",
    indicator: "solid",
  },
  VOIDED: {
    label: "Voided",
    badgeClasses:
      "bg-zinc-500/12 text-zinc-700 dark:text-zinc-400 border-zinc-500/25",
    dotClasses: "border-2 border-zinc-500 bg-transparent",
    indicator: "ring",
  },
  FAILED: {
    label: "Declined",
    badgeClasses:
      "bg-rose-500/12 text-rose-700 dark:text-rose-400 border-rose-500/25",
    dotClasses: "bg-rose-500",
    indicator: "solid",
  },
};

export interface PaymentStateBadgeProps {
  status: PaymentIntentStatus;
  className?: string;
}

export function PaymentStateBadge({
  status,
  className,
}: PaymentStateBadgeProps) {
  const config = PAYMENT_STATE_CONFIG[status];

  return (
    <Badge
      variant="outline"
      data-status={status}
      aria-label={`Payment status: ${config.label}`}
      className={cn(
        "gap-1.5 px-2 py-0.5 text-xs font-medium",
        config.badgeClasses,
        className
      )}
    >
      <span className="relative flex size-2 items-center justify-center" aria-hidden="true">
        {config.indicator === "ping" && (
          <span
            className={cn(
              "absolute inline-flex size-full animate-ping rounded-full opacity-75",
              config.dotClasses
            )}
          />
        )}
        <span
          className={cn(
            "relative inline-flex size-1.5 rounded-full",
            config.indicator === "pulse" && "animate-pulse",
            config.dotClasses
          )}
        />
      </span>
      <span>{config.label}</span>
    </Badge>
  );
}
