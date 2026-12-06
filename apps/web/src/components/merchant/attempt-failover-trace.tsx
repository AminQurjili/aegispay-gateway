import {
  AlertTriangle,
  ArrowDown,
  CheckCircle2,
  Clock,
  ShieldAlert,
  Shuffle,
  XCircle,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { formatTimestamp } from "@/components/merchant/portal-api";
import type { PaymentAttempt } from "@/lib/types";
import { cn } from "@/lib/utils";

interface AttemptFailoverTraceProps {
  attempts: PaymentAttempt[];
}

function getAttemptBadgeMeta(status: string): {
  label: string;
  classes: string;
  icon: React.ComponentType<{ className?: string }>;
} {
  switch (status) {
    case "CAPTURED":
      return {
        label: "Captured",
        classes:
          "border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400",
        icon: CheckCircle2,
      };
    case "AUTHORIZED":
      return {
        label: "Authorized",
        classes:
          "border-sky-500/30 bg-sky-500/12 text-sky-700 dark:text-sky-400",
        icon: CheckCircle2,
      };
    case "SOFT_DECLINED":
      return {
        label: "Soft Declined",
        classes:
          "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400",
        icon: AlertTriangle,
      };
    case "HARD_DECLINED":
      return {
        label: "Hard Declined",
        classes:
          "border-rose-500/30 bg-rose-500/12 text-rose-700 dark:text-rose-400",
        icon: XCircle,
      };
    case "TIMEOUT_AMBIGUOUS":
      return {
        label: "Timeout Ambiguous",
        classes:
          "border-orange-500/30 bg-orange-500/15 text-orange-700 dark:text-orange-400",
        icon: Clock,
      };
    case "REQUIRES_3DS":
      return {
        label: "3DS Required",
        classes:
          "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400",
        icon: ShieldAlert,
      };
    case "VOIDED":
      return {
        label: "Voided",
        classes:
          "border-zinc-500/30 bg-zinc-500/12 text-zinc-700 dark:text-zinc-400",
        icon: XCircle,
      };
    default:
      return {
        label: status,
        classes:
          "border-slate-500/30 bg-slate-500/12 text-slate-700 dark:text-slate-300",
        icon: Clock,
      };
  }
}

export function AttemptFailoverTrace({ attempts }: AttemptFailoverTraceProps) {
  if (attempts.length === 0) {
    return (
      <div className="rounded-lg border border-dashed p-6 text-center text-sm text-muted-foreground">
        No upstream PoP routing attempts recorded yet. Confirm the payment
        intent on Hosted Checkout to initiate processing.
      </div>
    );
  }

  const ordered = [...attempts].sort(
    (a, b) => a.attempt_number - b.attempt_number
  );

  return (
    <div className="space-y-3" data-testid="attempt-failover-trace">
      {ordered.map((attempt, index) => {
        const meta = getAttemptBadgeMeta(attempt.status);
        const StatusIcon = meta.icon;
        const nextAttempt = ordered[index + 1];
        const showFailoverBridge =
          Boolean(nextAttempt) &&
          (attempt.status === "SOFT_DECLINED" ||
            attempt.status === "TIMEOUT_AMBIGUOUS");

        return (
          <div key={attempt.id} className="space-y-2">
            <div
              data-testid={`attempt-row-${attempt.attempt_number}`}
              className={cn(
                "rounded-xl border bg-card p-4 transition-colors",
                attempt.status === "SOFT_DECLINED" &&
                  "border-amber-500/30 bg-amber-500/5",
                (attempt.status === "CAPTURED" ||
                  attempt.status === "AUTHORIZED") &&
                  index > 0 &&
                  "border-emerald-500/35 bg-emerald-500/5"
              )}
            >
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-mono text-xs font-semibold text-muted-foreground">
                      Attempt #{attempt.attempt_number}
                    </span>
                    <span className="font-mono text-sm font-semibold text-foreground">
                      {attempt.provider_id}
                    </span>
                    <Badge variant="outline" className={cn("gap-1", meta.classes)}>
                      <StatusIcon className="size-3" />
                      <span>{meta.label}</span>
                    </Badge>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {formatTimestamp(attempt.created_at)}
                  </p>
                </div>

                <div className="flex flex-wrap items-center gap-3 font-mono text-xs tabular-nums">
                  {attempt.latency_ms !== null && (
                    <span className="rounded-md bg-muted px-2 py-1 text-foreground">
                      {attempt.latency_ms}ms
                    </span>
                  )}
                  {attempt.auth_code && (
                    <span className="rounded-md border border-emerald-500/25 bg-emerald-500/10 px-2 py-1 text-emerald-700 dark:text-emerald-400">
                      Auth: {attempt.auth_code}
                    </span>
                  )}
                </div>
              </div>

              {(attempt.canonical_decline_code ||
                attempt.raw_provider_code ||
                attempt.pop_reference) && (
                <div className="mt-3 flex flex-wrap gap-x-5 gap-y-1 border-t pt-2.5 text-xs text-muted-foreground">
                  {attempt.canonical_decline_code && (
                    <span>
                      Canonical Code:{" "}
                      <code className="font-mono font-medium text-foreground">
                        {attempt.canonical_decline_code}
                      </code>
                    </span>
                  )}
                  {attempt.raw_provider_code && (
                    <span>
                      Raw Provider Code:{" "}
                      <code className="font-mono font-medium text-foreground">
                        {attempt.raw_provider_code}
                      </code>
                    </span>
                  )}
                  {attempt.pop_reference && (
                    <span>
                      PoP Reference:{" "}
                      <code className="font-mono text-foreground">
                        {attempt.pop_reference}
                      </code>
                    </span>
                  )}
                </div>
              )}
            </div>

            {showFailoverBridge && nextAttempt && (
              <div
                className="flex items-center gap-2 px-4 py-1 text-xs font-medium text-primary"
                data-testid="automatic-failover-indicator"
              >
                <ArrowDown className="size-3.5" />
                <Shuffle className="size-3.5" />
                <span>
                  Automatic Failover triggered ({attempt.provider_id} &rarr;{" "}
                  {nextAttempt.provider_id})
                </span>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
