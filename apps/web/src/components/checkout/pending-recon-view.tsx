"use client";

import { Clock, Loader2, ShieldAlert } from "lucide-react";
import type { PublicCheckoutIntent } from "@/lib/types";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";

export interface PendingReconViewProps {
  intent: PublicCheckoutIntent;
}

export function PendingReconView({ intent }: PendingReconViewProps) {
  return (
    <div
      className="space-y-5 rounded-2xl border border-orange-500/30 bg-orange-500/5 p-6 text-center"
      data-testid="pending-recon-view"
    >
      <div className="mx-auto flex size-14 items-center justify-center rounded-full border border-orange-500/30 bg-orange-500/15 text-orange-600 dark:text-orange-400">
        <Loader2 className="size-7 animate-spin" aria-hidden="true" />
      </div>

      <div className="space-y-2">
        <div className="flex justify-center">
          <PaymentStateBadge status={intent.status} />
        </div>
        <h2 className="text-xl font-bold tracking-tight text-foreground">
          Verifying with Bank...
        </h2>
        <p className="mx-auto max-w-md text-xs leading-relaxed text-muted-foreground">
          The upstream processor timed out before sending a final response. To
          protect against duplicate charges, AegisPay placed this intent in{" "}
          <code className="font-mono text-foreground">UNKNOWN_PENDING_RECON</code>{" "}
          and is actively polling the issuer reconciliation worker.
        </p>
      </div>

      <div className="mx-auto max-w-sm space-y-2 rounded-xl border border-border bg-card p-3.5 text-left text-xs">
        <div className="flex items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 text-muted-foreground">
            <Clock className="size-3.5" aria-hidden="true" />
            Live Status Polling
          </span>
          <span className="font-mono text-orange-600 dark:text-orange-400">
            Every 1.5s
          </span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">Intent Reference</span>
          <span className="truncate font-mono text-foreground">{intent.id}</span>
        </div>
      </div>

      <div className="inline-flex items-center gap-1.5 text-[11px] text-muted-foreground">
        <ShieldAlert className="size-3.5 text-orange-500" aria-hidden="true" />
        <span>This page will update automatically once settled.</span>
      </div>
    </div>
  );
}
