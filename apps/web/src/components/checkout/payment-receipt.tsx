"use client";

import Link from "next/link";
import { CheckCircle2, Printer, RotateCcw, ShieldCheck } from "lucide-react";
import type { PublicCheckoutIntent } from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import { getBrandDisplayLabel } from "@/components/checkout/card-utils";
import { Button } from "@/components/ui/button";

export interface PaymentReceiptProps {
  intent: PublicCheckoutIntent;
}

export function PaymentReceipt({ intent }: PaymentReceiptProps) {
  const isAuthorizedHold = intent.status === "AUTHORIZED";

  return (
    <div
      className="animate-in fade-in-0 zoom-in-95 space-y-6 rounded-2xl border border-emerald-500/30 bg-emerald-500/5 p-6 duration-300"
      data-testid="payment-receipt"
    >
      <div className="flex flex-col items-center space-y-3 text-center">
        <div className="flex size-14 items-center justify-center rounded-full border border-emerald-500/30 bg-emerald-500/15 text-emerald-600 dark:text-emerald-400">
          <CheckCircle2 className="size-8" aria-hidden="true" />
        </div>
        <div className="space-y-1">
          <PaymentStateBadge status={intent.status} />
          <h2 className="pt-1 text-xl font-bold tracking-tight text-foreground">
            {isAuthorizedHold
              ? "Payment Authorized (Hold Placed)"
              : "Payment Confirmed & Captured"}
          </h2>
          <p className="text-xs text-muted-foreground">
            Double-entry ledger journal committed atomically.
          </p>
        </div>

        <MoneyDisplay
          amountMinor={intent.amount_minor}
          currency={intent.currency}
          includeCode
          className="text-3xl font-bold text-foreground"
        />
      </div>

      <dl className="divide-y divide-border/70 rounded-xl border border-border bg-card text-xs">
        <div className="flex items-center justify-between gap-3 px-4 py-2.5">
          <dt className="text-muted-foreground">Merchant</dt>
          <dd className="font-medium text-foreground">{intent.merchant_name}</dd>
        </div>
        <div className="flex items-center justify-between gap-3 px-4 py-2.5">
          <dt className="text-muted-foreground">Payment Intent ID</dt>
          <dd
            className="truncate font-mono text-foreground"
            data-testid="receipt-intent-id"
          >
            {intent.id}
          </dd>
        </div>
        <div className="flex items-center justify-between gap-3 px-4 py-2.5">
          <dt className="text-muted-foreground">Authorization Code</dt>
          <dd
            className="font-mono font-semibold text-emerald-700 dark:text-emerald-400"
            data-testid="receipt-auth-code"
          >
            {intent.auth_code ?? "VERIFIED"}
          </dd>
        </div>
        <div className="flex items-center justify-between gap-3 px-4 py-2.5">
          <dt className="text-muted-foreground">Payment Method</dt>
          <dd className="font-mono text-foreground tabular-nums">
            {intent.card_brand
              ? `${getBrandDisplayLabel(intent.card_brand)} •••• ${intent.card_last4 ?? "****"}`
              : "Tokenized Card"}
          </dd>
        </div>
        <div className="flex items-center justify-between gap-3 px-4 py-2.5">
          <dt className="text-muted-foreground">Capture Mode</dt>
          <dd className="font-mono text-foreground">{intent.capture_method}</dd>
        </div>
        <div className="flex items-center justify-between gap-3 px-4 py-2.5">
          <dt className="text-muted-foreground">Timestamp</dt>
          <dd className="font-mono text-foreground tabular-nums">
            {new Date(intent.created_at).toLocaleString()}
          </dd>
        </div>
      </dl>

      <div className="flex flex-wrap items-center justify-between gap-3 print:hidden">
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => window.print()}
          data-testid="receipt-print-button"
        >
          <Printer className="size-4" aria-hidden="true" />
          Print Receipt
        </Button>

        <Button asChild size="sm">
          <Link href="/sandbox">
            <RotateCcw className="size-4" aria-hidden="true" />
            New Sandbox Payment
          </Link>
        </Button>
      </div>

      <div className="flex items-center justify-center gap-1.5 text-[11px] text-muted-foreground">
        <ShieldCheck className="size-3.5 text-primary" aria-hidden="true" />
        <span>Cryptographic Zero-PAN Receipt • AegisPay Gateway</span>
      </div>
    </div>
  );
}
