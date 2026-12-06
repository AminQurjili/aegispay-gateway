"use client";

import { useState } from "react";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowLeft,
  Ban,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Code2,
  Copy,
  CreditCard,
  RefreshCw,
  RotateCcw,
} from "lucide-react";
import { toast } from "sonner";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import { AttemptFailoverTrace } from "@/components/merchant/attempt-failover-trace";
import {
  CapturePaymentDialog,
  RefundPaymentDialog,
  VoidPaymentDialog,
} from "@/components/merchant/payment-action-dialogs";
import {
  fetchPortalPayment,
  formatTimestamp,
  portalQueryKeys,
} from "@/components/merchant/portal-api";

export default function MerchantPaymentDetailPage() {
  const params = useParams<{ id: string }>();
  const intentId = params?.id ?? "";

  const [captureOpen, setCaptureOpen] = useState(false);
  const [voidOpen, setVoidOpen] = useState(false);
  const [refundOpen, setRefundOpen] = useState(false);
  const [jsonExpanded, setJsonExpanded] = useState(false);
  const [copiedId, setCopiedId] = useState(false);

  const {
    data: intent,
    isLoading,
    isError,
    error,
    refetch,
    isFetching,
  } = useQuery({
    queryKey: portalQueryKeys.payment(intentId),
    queryFn: () => fetchPortalPayment(intentId),
    enabled: intentId.length > 0,
  });

  async function handleCopyId() {
    if (!intent) return;
    try {
      await navigator.clipboard.writeText(intent.id);
      setCopiedId(true);
      toast.success("Payment Intent ID copied");
      setTimeout(() => setCopiedId(false), 2000);
    } catch {
      toast.error("Unable to copy ID");
    }
  }

  if (isLoading) {
    return (
      <div className="space-y-6">
        <Skeleton className="h-6 w-40" />
        <Skeleton className="h-28 w-full rounded-xl" />
        <Skeleton className="h-64 w-full rounded-xl" />
        <Skeleton className="h-48 w-full rounded-xl" />
      </div>
    );
  }

  if (isError || !intent) {
    return (
      <div className="space-y-4">
        <Button variant="ghost" size="sm" asChild>
          <Link href="/dashboard/payments">
            <ArrowLeft className="size-4" />
            <span>Back to Payments</span>
          </Link>
        </Button>
        <Alert variant="destructive">
          <AlertTriangle className="size-4" />
          <AlertTitle>Payment intent unavailable</AlertTitle>
          <AlertDescription className="mt-2 flex flex-wrap items-center justify-between gap-2">
            <span>
              {error instanceof Error
                ? error.message
                : "Could not load payment intent details."}
            </span>
            <Button variant="outline" size="sm" onClick={() => refetch()}>
              Retry
            </Button>
          </AlertDescription>
        </Alert>
      </div>
    );
  }

  const remainingCapturable = Math.max(
    0,
    intent.authorized_minor - intent.captured_minor
  );
  const remainingRefundable = Math.max(
    0,
    intent.captured_minor - intent.refunded_minor
  );

  const canCapture =
    (intent.status === "AUTHORIZED" || intent.status === "PARTIALLY_CAPTURED") &&
    remainingCapturable > 0;
  const canVoid =
    intent.status === "AUTHORIZED" ||
    intent.status === "CREATED" ||
    intent.status === "REQUIRES_ACTION";
  const canRefund =
    (intent.status === "CAPTURED" ||
      intent.status === "PARTIALLY_CAPTURED" ||
      intent.status === "PARTIALLY_REFUNDED") &&
    remainingRefundable > 0;

  const attempts = intent.attempts ?? [];
  const refunds = intent.refunds ?? [];
  const ledgerEntries = intent.ledger_entries ?? [];

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Button variant="ghost" size="sm" asChild>
          <Link href="/dashboard/payments">
            <ArrowLeft className="size-4" />
            <span>Back to Payments</span>
          </Link>
        </Button>

        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => refetch()}
          disabled={isFetching}
        >
          <RefreshCw
            className={`size-3.5 ${isFetching ? "animate-spin" : ""}`}
          />
          <span>Refresh</span>
        </Button>
      </div>

      {/* Header Card with Authoritative State + Contextual Actions */}
      <Card>
        <CardContent className="pt-4">
          <div className="flex flex-col gap-4 lg:flex-row lg:items-center lg:justify-between">
            <div className="space-y-2">
              <div className="flex flex-wrap items-center gap-3">
                <span className="text-3xl font-semibold tracking-tight">
                  <MoneyDisplay
                    amountMinor={intent.amount_minor}
                    currency={intent.currency}
                    includeCode
                  />
                </span>
                <PaymentStateBadge status={intent.status} />
                <Badge variant="secondary" className="font-mono text-xs">
                  {intent.capture_method}
                </Badge>
              </div>

              <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <span className="font-mono">{intent.id}</span>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  onClick={handleCopyId}
                  aria-label="Copy payment intent ID"
                >
                  {copiedId ? (
                    <Check className="size-3 text-emerald-500" />
                  ) : (
                    <Copy className="size-3" />
                  )}
                </Button>
                <span>&middot;</span>
                <span>Created {formatTimestamp(intent.created_at)}</span>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              {canCapture && (
                <Button
                  type="button"
                  onClick={() => setCaptureOpen(true)}
                  data-testid="action-capture-btn"
                >
                  <CheckCircle2 className="size-4" />
                  <span>Capture</span>
                </Button>
              )}
              {canVoid && (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setVoidOpen(true)}
                  data-testid="action-void-btn"
                >
                  <Ban className="size-4" />
                  <span>Void</span>
                </Button>
              )}
              {canRefund && (
                <Button
                  type="button"
                  variant="secondary"
                  onClick={() => setRefundOpen(true)}
                  data-testid="action-refund-btn"
                >
                  <RotateCcw className="size-4" />
                  <span>Refund</span>
                </Button>
              )}
            </div>
          </div>

          {/* Monetary Breakdown Strip */}
          <div className="mt-5 grid gap-3 border-t pt-4 sm:grid-cols-2 lg:grid-cols-4">
            <div className="rounded-lg bg-muted/40 p-3">
              <p className="text-xs text-muted-foreground">Authorized</p>
              <p className="mt-1 text-base font-semibold">
                <MoneyDisplay
                  amountMinor={intent.authorized_minor}
                  currency={intent.currency}
                  includeCode
                />
              </p>
            </div>
            <div className="rounded-lg bg-muted/40 p-3">
              <p className="text-xs text-muted-foreground">Captured</p>
              <p className="mt-1 text-base font-semibold">
                <MoneyDisplay
                  amountMinor={intent.captured_minor}
                  currency={intent.currency}
                  includeCode
                />
              </p>
            </div>
            <div className="rounded-lg bg-muted/40 p-3">
              <p className="text-xs text-muted-foreground">Refunded</p>
              <p className="mt-1 text-base font-semibold">
                <MoneyDisplay
                  amountMinor={intent.refunded_minor}
                  currency={intent.currency}
                  includeCode
                />
              </p>
            </div>
            <div className="rounded-lg bg-muted/40 p-3">
              <p className="text-xs text-muted-foreground">Payment Method</p>
              <p className="mt-1 flex items-center gap-1.5 font-mono text-sm font-medium">
                <CreditCard className="size-3.5 text-muted-foreground" />
                {intent.card ? (
                  <span>
                    {intent.card.brand} &bull;&bull;&bull;&bull;{" "}
                    {intent.card.last4} ({String(intent.card.exp_month).padStart(2, "0")}/
                    {intent.card.exp_year})
                  </span>
                ) : (
                  <span>No card attached</span>
                )}
              </p>
            </div>
          </div>
        </CardContent>
      </Card>

      {intent.status === "UNKNOWN_PENDING_RECON" && (
        <Alert className="border-orange-500/30 bg-orange-500/10">
          <Clock className="size-4 text-orange-500" />
          <AlertTitle>Ambiguous Upstream Response — Pending Reconciliation</AlertTitle>
          <AlertDescription>
            An upstream PoP timeout or 5xx occurred. AegisPay preserved funds
            safety by locking this intent in{" "}
            <code className="font-mono font-medium">UNKNOWN_PENDING_RECON</code>{" "}
            until the reconciliation worker or Ops team confirms the final PoP
            outcome.
          </AlertDescription>
        </Alert>
      )}

      {intent.status === "FAILED" &&
        (intent.failure_code || intent.failure_message) && (
          <Alert variant="destructive">
            <AlertTriangle className="size-4" />
            <AlertTitle>
              Payment Declined{" "}
              {intent.failure_code ? `(${intent.failure_code})` : ""}
            </AlertTitle>
            <AlertDescription>
              {intent.failure_message ||
                "Upstream acquirer declined this transaction."}
            </AlertDescription>
          </Alert>
        )}

      {/* Chronological Attempt & Failover Trace */}
      <Card>
        <CardHeader>
          <CardTitle>Chronological Attempt &amp; Failover Trace</CardTitle>
          <CardDescription>
            Upstream acquirer routing sequence, latency telemetry, and
            automatic soft-decline failover decisions.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <AttemptFailoverTrace attempts={attempts} />
        </CardContent>
      </Card>

      {/* Refunds History */}
      {refunds.length > 0 && (
        <Card>
          <CardHeader>
            <CardTitle>Refunds</CardTitle>
            <CardDescription>
              Partial and full refunds committed against this intent
            </CardDescription>
          </CardHeader>
          <CardContent>
            <Table data-testid="intent-refunds-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Refund ID</TableHead>
                  <TableHead>Amount</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead>Reason</TableHead>
                  <TableHead className="text-right">Created</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {refunds.map((rf) => (
                  <TableRow key={rf.id}>
                    <TableCell className="font-mono text-xs">{rf.id}</TableCell>
                    <TableCell className="font-medium">
                      <MoneyDisplay
                        amountMinor={rf.amount_minor}
                        currency={rf.currency}
                        includeCode
                      />
                    </TableCell>
                    <TableCell>
                      <Badge variant="outline" className="font-mono text-xs">
                        {rf.status}
                      </Badge>
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">
                      {rf.reason || "—"}
                    </TableCell>
                    <TableCell className="text-right font-mono text-xs text-muted-foreground">
                      {formatTimestamp(rf.created_at)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </CardContent>
        </Card>
      )}

      {/* Linked Double-Entry Ledger Postings */}
      <Card>
        <CardHeader>
          <CardTitle>Linked Ledger Entries</CardTitle>
          <CardDescription>
            Immutable double-entry postings recorded for this payment intent
          </CardDescription>
        </CardHeader>
        <CardContent>
          {ledgerEntries.length === 0 ? (
            <div className="rounded-lg border border-dashed p-6 text-center text-sm text-muted-foreground">
              No ledger entries posted for this payment intent yet.
            </div>
          ) : (
            <Table data-testid="intent-ledger-entries-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Event Type</TableHead>
                  <TableHead>Account Code</TableHead>
                  <TableHead>Direction</TableHead>
                  <TableHead>Amount</TableHead>
                  <TableHead>Description</TableHead>
                  <TableHead className="text-right">Posted At</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {ledgerEntries.map((entry) => (
                  <TableRow key={entry.entry_id}>
                    <TableCell>
                      <Badge variant="secondary" className="font-mono text-xs">
                        {entry.event_type}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      {entry.account_code}
                    </TableCell>
                    <TableCell>
                      <Badge
                        variant="outline"
                        className={
                          entry.direction === "CREDIT"
                            ? "border-emerald-500/30 bg-emerald-500/10 font-mono text-xs text-emerald-700 dark:text-emerald-400"
                            : "border-sky-500/30 bg-sky-500/10 font-mono text-xs text-sky-700 dark:text-sky-400"
                        }
                      >
                        {entry.direction}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-medium">
                      <MoneyDisplay
                        amountMinor={entry.amount_minor}
                        currency={entry.currency}
                        includeCode
                      />
                    </TableCell>
                    <TableCell className="max-w-64 truncate text-xs text-muted-foreground">
                      {entry.description}
                    </TableCell>
                    <TableCell className="text-right font-mono text-xs text-muted-foreground">
                      {formatTimestamp(entry.created_at)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Collapsible Raw Canonical JSON Inspector */}
      <Card>
        <CardHeader className="pb-3">
          <button
            type="button"
            onClick={() => setJsonExpanded((prev) => !prev)}
            className="flex w-full items-center justify-between text-left"
            aria-expanded={jsonExpanded}
            data-testid="raw-json-toggle"
          >
            <div className="flex items-center gap-2">
              <Code2 className="size-4 text-muted-foreground" />
              <CardTitle>Raw Canonical JSON Inspector</CardTitle>
              <Badge variant="outline" className="font-mono text-[10px]">
                PCI-SAFE / ZERO PAN
              </Badge>
            </div>
            {jsonExpanded ? (
              <ChevronDown className="size-4 text-muted-foreground" />
            ) : (
              <ChevronRight className="size-4 text-muted-foreground" />
            )}
          </button>
        </CardHeader>
        {jsonExpanded && (
          <CardContent>
            <pre
              data-testid="raw-json-viewer"
              className="max-h-96 overflow-auto rounded-lg border bg-muted/50 p-4 font-mono text-xs leading-relaxed text-foreground"
            >
              {JSON.stringify(intent, null, 2)}
            </pre>
          </CardContent>
        )}
      </Card>

      {/* Authoritative Action Modals */}
      <CapturePaymentDialog
        intent={intent}
        open={captureOpen}
        onOpenChange={setCaptureOpen}
      />
      <VoidPaymentDialog
        intent={intent}
        open={voidOpen}
        onOpenChange={setVoidOpen}
      />
      <RefundPaymentDialog
        intent={intent}
        open={refundOpen}
        onOpenChange={setRefundOpen}
      />
    </div>
  );
}
