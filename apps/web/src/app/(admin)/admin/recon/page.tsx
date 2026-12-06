"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  FileWarning,
  RefreshCw,
  Scale,
  SearchCode,
  Wrench,
} from "lucide-react";
import { toast } from "sonner";
import { ApiError, apiFetch } from "@/lib/api-client";
import { parseMajorToMinor } from "@/lib/money";
import type {
  PaymentIntent,
  ReconQueueItem,
  ResolveReconRequest,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import { useAdminContext } from "@/components/admin/admin-context";
import {
  formatDurationSeconds,
  formatTimestamp,
} from "@/components/admin/admin-utils";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
} from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";

type ResolutionKind = ResolveReconRequest["resolution"];

const DECLINE_CODES = [
  "PROCESSING_ERROR",
  "GATEWAY_TIMEOUT",
  "INSUFFICIENT_FUNDS",
  "DO_NOT_HONOR",
  "EXPIRED_CARD",
  "FRAUD_SUSPECTED",
  "AUTHENTICATION_FAILED",
] as const;

interface ManualResolveFormState {
  resolution: ResolutionKind;
  reason: string;
  ticket_ref: string;
  pop_reference: string;
  auth_code: string;
  captured_amount_major: string;
  decline_code: string;
}

export default function AdminReconPage() {
  const { canWrite } = useAdminContext();
  const queryClient = useQueryClient();

  const [inquiringIntentId, setInquiringIntentId] = useState<string | null>(
    null
  );
  const [resolvingItem, setResolvingItem] = useState<ReconQueueItem | null>(
    null
  );
  const [resolveForm, setResolveForm] = useState<ManualResolveFormState>({
    resolution: "FAILED",
    reason: "",
    ticket_ref: "",
    pop_reference: "",
    auth_code: "",
    captured_amount_major: "",
    decline_code: "PROCESSING_ERROR",
  });
  const [resolveError, setResolveError] = useState<string | null>(null);

  const reconQuery = useQuery({
    queryKey: ["admin", "recon", "queue"],
    queryFn: () => apiFetch<ReconQueueItem[]>("/v1/admin/recon/queue"),
    refetchInterval: 15_000,
  });

  const inquireMutation = useMutation({
    mutationFn: (intentId: string) =>
      apiFetch<PaymentIntent>(`/v1/admin/recon/${intentId}/inquire`, {
        method: "POST",
      }),
    onMutate: (intentId) => {
      setInquiringIntentId(intentId);
    },
    onSuccess: (updated) => {
      if (updated.status === "UNKNOWN_PENDING_RECON") {
        toast.info(
          `Inquiry complete for ${updated.id.slice(0, 8)}… — PoP still reports PENDING`
        );
      } else {
        toast.success(
          `Resolved ${updated.id.slice(0, 8)}… via PoP inquiry -> ${updated.status}`
        );
      }
      void queryClient.invalidateQueries({ queryKey: ["admin", "recon"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "overview"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "ledger"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError ? err.message : "PoP inquiry request failed"
      );
    },
    onSettled: () => {
      setInquiringIntentId(null);
    },
  });

  const resolveMutation = useMutation({
    mutationFn: ({
      intentId,
      payload,
    }: {
      intentId: string;
      payload: ResolveReconRequest;
    }) =>
      apiFetch<PaymentIntent>(`/v1/admin/recon/${intentId}/resolve`, {
        method: "POST",
        body: payload,
      }),
    onSuccess: (updated) => {
      toast.success(
        `Manually resolved ${updated.id.slice(0, 8)}… -> ${updated.status}`
      );
      setResolvingItem(null);
      setResolveError(null);
      void queryClient.invalidateQueries({ queryKey: ["admin", "recon"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "overview"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "ledger"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError
          ? err.message
          : "Manual reconciliation resolution failed";
      setResolveError(msg);
      toast.error(msg);
    },
  });

  function openResolveModal(item: ReconQueueItem) {
    const latestAttempt = item.attempts[item.attempts.length - 1];
    setResolvingItem(item);
    setResolveError(null);
    setResolveForm({
      resolution: "FAILED",
      reason: "",
      ticket_ref: "",
      pop_reference: latestAttempt?.pop_reference ?? "",
      auth_code: latestAttempt?.auth_code ?? "",
      captured_amount_major: "",
      decline_code: "PROCESSING_ERROR",
    });
  }

  function handleResolveSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!resolvingItem) return;
    setResolveError(null);

    const trimmedReason = resolveForm.reason.trim();
    if (!trimmedReason) {
      setResolveError(
        "A mandatory non-empty audit reason note is required for manual resolution."
      );
      return;
    }

    let capturedMinor: number | undefined;
    if (
      resolveForm.resolution === "CAPTURED" &&
      resolveForm.captured_amount_major.trim().length > 0
    ) {
      const parsed = parseMajorToMinor(
        resolveForm.captured_amount_major,
        resolvingItem.intent.currency
      );
      if (parsed === null || parsed <= 0n) {
        setResolveError(
          `Captured amount must be a valid positive ${resolvingItem.intent.currency} amount.`
        );
        return;
      }
      if (parsed > BigInt(resolvingItem.intent.amount_minor)) {
        setResolveError(
          "Captured amount cannot exceed the original payment intent amount."
        );
        return;
      }
      capturedMinor = Number(parsed);
    }

    const payload: ResolveReconRequest = {
      resolution: resolveForm.resolution,
      reason: trimmedReason,
      ticket_ref: resolveForm.ticket_ref.trim() || undefined,
      pop_reference:
        resolveForm.resolution !== "FAILED"
          ? resolveForm.pop_reference.trim() || undefined
          : undefined,
      auth_code:
        resolveForm.resolution === "AUTHORIZED" ||
        resolveForm.resolution === "CAPTURED"
          ? resolveForm.auth_code.trim() || undefined
          : undefined,
      captured_amount_minor: capturedMinor,
      decline_code:
        resolveForm.resolution === "FAILED"
          ? resolveForm.decline_code
          : undefined,
    };

    resolveMutation.mutate({
      intentId: resolvingItem.intent.id,
      payload,
    });
  }

  const queue = reconQuery.data ?? [];
  const oldestAgeSeconds = queue.reduce(
    (max, item) => Math.max(max, item.age_seconds),
    0
  );

  return (
    <div className="space-y-6" data-testid="admin-recon-page">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            Reconciliation Workbench
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Triage and resolve payment intents stranded in{" "}
            <code className="font-mono text-xs text-orange-400">
              UNKNOWN_PENDING_RECON
            </code>{" "}
            after upstream PoP timeouts or 5xx ambiguity.
          </p>
        </div>

        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => reconQuery.refetch()}
          disabled={reconQuery.isFetching}
        >
          <RefreshCw
            className={cn(
              "size-3.5",
              reconQuery.isFetching && "animate-spin"
            )}
          />
          <span>Refresh Queue</span>
        </Button>
      </div>

      {/* Queue Summary Cards */}
      <div className="grid gap-4 sm:grid-cols-3">
        <Card>
          <CardHeader className="pb-2">
            <CardDescription className="text-xs uppercase tracking-wider">
              Stranded Intents
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div
              className={cn(
                "font-mono text-2xl font-semibold",
                queue.length > 0 ? "text-orange-400" : "text-emerald-400"
              )}
              data-testid="recon-queue-count"
            >
              {queue.length}
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="pb-2">
            <CardDescription className="text-xs uppercase tracking-wider">
              Oldest Pending Age
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="font-mono text-2xl font-semibold">
              {queue.length > 0 ? formatDurationSeconds(oldestAgeSeconds) : "0s"}
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="pb-2">
            <CardDescription className="text-xs uppercase tracking-wider">
              Resolution Policy
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="text-xs text-muted-foreground">
              Prefer automated <strong>PoP Inquiry</strong> first. Manual
              resolution writes a cryptographic{" "}
              <code className="font-mono">ReconciliationProof</code> + audit log.
            </div>
          </CardContent>
        </Card>
      </div>

      {/* Recon Queue List */}
      {reconQuery.isLoading ? (
        <div className="space-y-3" data-testid="recon-loading">
          {Array.from({ length: 3 }).map((_, i) => (
            <Skeleton key={i} className="h-32 w-full rounded-xl" />
          ))}
        </div>
      ) : reconQuery.isError ? (
        <Alert variant="destructive">
          <AlertTriangle className="size-4" />
          <AlertTitle>Failed to load reconciliation queue</AlertTitle>
          <AlertDescription>
            {reconQuery.error instanceof Error
              ? reconQuery.error.message
              : "Unable to query /v1/admin/recon/queue"}
          </AlertDescription>
        </Alert>
      ) : queue.length === 0 ? (
        <Card data-testid="recon-empty-state">
          <CardContent className="flex flex-col items-center justify-center gap-3 py-14 text-center">
            <div className="flex size-12 items-center justify-center rounded-full border border-emerald-500/35 bg-emerald-500/12 text-emerald-400">
              <CheckCircle2 className="size-6" />
            </div>
            <div>
              <h2 className="text-base font-semibold">
                Reconciliation Queue Clear
              </h2>
              <p className="mt-1 max-w-md text-sm text-muted-foreground">
                Zero payment intents are currently awaiting timeout inquiry or
                manual reconciliation proof.
              </p>
            </div>
          </CardContent>
        </Card>
      ) : (
        <div className="space-y-4" data-testid="recon-queue">
          {queue.map((item) => {
            const latestAttempt = item.attempts[item.attempts.length - 1];
            const isInquiringThis = inquiringIntentId === item.intent.id;

            return (
              <Card
                key={item.intent.id}
                className="border-orange-500/30"
                data-testid={`recon-item-${item.intent.id}`}
              >
                <CardHeader className="border-b border-border/50 pb-3">
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <div className="space-y-1">
                      <div className="flex flex-wrap items-center gap-2.5">
                        <PaymentStateBadge status={item.intent.status} />
                        <span className="font-mono text-sm font-semibold">
                          {item.intent.id}
                        </span>
                        <Badge variant="outline" className="font-mono text-xs">
                          <Clock className="size-3" />
                          Age: {formatDurationSeconds(item.age_seconds)}
                        </Badge>
                      </div>
                      <CardDescription>
                        Merchant: <strong>{item.merchant_name}</strong> (
                        <span className="font-mono text-xs">
                          {item.intent.merchant_id}
                        </span>
                        ) • Updated {formatTimestamp(item.intent.updated_at)}
                      </CardDescription>
                    </div>

                    <div className="text-right">
                      <div className="text-lg font-semibold">
                        <MoneyDisplay
                          amountMinor={item.intent.amount_minor}
                          currency={item.intent.currency}
                          includeCode
                        />
                      </div>
                      <div className="font-mono text-xs text-muted-foreground">
                        {item.intent.capture_method} CAPTURE
                      </div>
                    </div>
                  </div>
                </CardHeader>

                <CardContent className="space-y-4 pt-4">
                  {/* Attempt Trace */}
                  {item.attempts.length === 0 ? (
                    <div className="flex items-center gap-2 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-300">
                      <FileWarning className="size-4 shrink-0" />
                      <span>
                        No upstream attempt recorded; use Audited Manual
                        Resolution to settle or fail.
                      </span>
                    </div>
                  ) : (
                    <div className="rounded-lg border border-border/60 bg-[#090B10] p-3 text-xs text-slate-200">
                      <div className="mb-2 flex items-center justify-between font-mono text-[11px] uppercase tracking-wider text-slate-400">
                        <span>
                          Upstream Attempt Trace ({item.attempts.length})
                        </span>
                        {latestAttempt && (
                          <span>
                            Latest PoP:{" "}
                            <strong className="text-amber-300">
                              {latestAttempt.provider_id}
                            </strong>
                          </span>
                        )}
                      </div>
                      <div className="space-y-1.5 font-mono">
                        {item.attempts.map((attempt) => (
                          <div
                            key={attempt.id}
                            className="flex flex-wrap items-center justify-between gap-2 rounded border border-slate-800 bg-[#11151F] px-2.5 py-1.5"
                          >
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="text-slate-400">
                                #{attempt.attempt_number}
                              </span>
                              <span className="text-emerald-300">
                                {attempt.provider_id}
                              </span>
                              <Badge
                                variant="outline"
                                className="border-slate-700 font-mono text-[10px] text-slate-200"
                              >
                                {attempt.status}
                              </Badge>
                              {attempt.pop_reference && (
                                <span className="text-slate-400">
                                  ref: {attempt.pop_reference}
                                </span>
                              )}
                            </div>
                            <div className="flex items-center gap-3 text-slate-400">
                              <span>attempt: {attempt.id.slice(0, 8)}…</span>
                              {attempt.latency_ms !== null && (
                                <span>{attempt.latency_ms}ms</span>
                              )}
                            </div>
                          </div>
                        ))}
                      </div>
                    </div>
                  )}

                  {/* Actions */}
                  <div className="flex flex-wrap items-center justify-end gap-2.5">
                    <Button
                      type="button"
                      variant="outline"
                      disabled={
                        !canWrite ||
                        item.attempts.length === 0 ||
                        isInquiringThis ||
                        inquireMutation.isPending
                      }
                      onClick={() => inquireMutation.mutate(item.intent.id)}
                      data-testid={`recon-inquire-btn-${item.intent.id}`}
                    >
                      <SearchCode className="size-4" />
                      <span>
                        {isInquiringThis
                          ? "Inquiring PoP..."
                          : "Run PoP Inquiry Now"}
                      </span>
                    </Button>

                    <Button
                      type="button"
                      disabled={!canWrite}
                      onClick={() => openResolveModal(item)}
                      data-testid={`recon-manual-resolve-btn-${item.intent.id}`}
                    >
                      <Wrench className="size-4" />
                      <span>Audited Manual Resolution</span>
                    </Button>
                  </div>
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}

      {/* Audited Manual Resolution Modal */}
      <Dialog
        open={resolvingItem !== null}
        onOpenChange={(open) => {
          if (!open) setResolvingItem(null);
        }}
      >
        <DialogContent
          className="sm:max-w-lg"
          data-testid="recon-manual-resolve-dialog"
        >
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <Scale className="size-4 text-amber-400" />
              Audited Manual Reconciliation Resolution
            </DialogTitle>
            <DialogDescription>
              {resolvingItem
                ? `Intent ${resolvingItem.intent.id} (${resolvingItem.merchant_name})`
                : ""}
            </DialogDescription>
          </DialogHeader>

          {resolvingItem && (
            <form onSubmit={handleResolveSubmit} className="space-y-4">
              {resolveError && (
                <Alert variant="destructive">
                  <AlertTriangle className="size-4" />
                  <AlertDescription>{resolveError}</AlertDescription>
                </Alert>
              )}

              <div className="flex items-center justify-between rounded-lg border border-border/70 bg-muted/30 px-3 py-2 text-xs">
                <span className="text-muted-foreground">Intent Amount</span>
                <span className="font-semibold">
                  <MoneyDisplay
                    amountMinor={resolvingItem.intent.amount_minor}
                    currency={resolvingItem.intent.currency}
                    includeCode
                  />
                </span>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="recon-resolution-select">
                    Target State Resolution
                  </Label>
                  <Select
                    value={resolveForm.resolution}
                    onValueChange={(v) =>
                      setResolveForm((prev) => ({
                        ...prev,
                        resolution: v as ResolutionKind,
                      }))
                    }
                  >
                    <SelectTrigger
                      id="recon-resolution-select"
                      className="w-full"
                      data-testid="recon-resolution-select"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="FAILED">FAILED (Decline)</SelectItem>
                      <SelectItem value="AUTHORIZED">
                        AUTHORIZED (Hold)
                      </SelectItem>
                      <SelectItem value="CAPTURED">
                        CAPTURED (Settled)
                      </SelectItem>
                      <SelectItem value="VOIDED">VOIDED (Released)</SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="recon-ticket-ref">
                    Incident / Ticket Ref (Optional)
                  </Label>
                  <Input
                    id="recon-ticket-ref"
                    value={resolveForm.ticket_ref}
                    onChange={(e) =>
                      setResolveForm((prev) => ({
                        ...prev,
                        ticket_ref: e.target.value,
                      }))
                    }
                    placeholder="INC-4092"
                    className="font-mono"
                  />
                </div>
              </div>

              {resolveForm.resolution === "CAPTURED" && (
                <div className="space-y-1.5">
                  <Label htmlFor="recon-captured-amount">
                    Captured Amount ({resolvingItem.intent.currency} major
                    units, blank = full amount)
                  </Label>
                  <Input
                    id="recon-captured-amount"
                    value={resolveForm.captured_amount_major}
                    onChange={(e) =>
                      setResolveForm((prev) => ({
                        ...prev,
                        captured_amount_major: e.target.value,
                      }))
                    }
                    placeholder="Leave blank for full intent amount"
                    className="font-mono"
                  />
                </div>
              )}

              {resolveForm.resolution !== "FAILED" && (
                <div className="grid gap-3 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label htmlFor="recon-pop-ref">
                      PoP Reference (Optional)
                    </Label>
                    <Input
                      id="recon-pop-ref"
                      value={resolveForm.pop_reference}
                      onChange={(e) =>
                        setResolveForm((prev) => ({
                          ...prev,
                          pop_reference: e.target.value,
                        }))
                      }
                      placeholder="pop_ref_..."
                      className="font-mono"
                    />
                  </div>
                  {(resolveForm.resolution === "AUTHORIZED" ||
                    resolveForm.resolution === "CAPTURED") && (
                    <div className="space-y-1.5">
                      <Label htmlFor="recon-auth-code">
                        Issuer Auth Code (Optional)
                      </Label>
                      <Input
                        id="recon-auth-code"
                        value={resolveForm.auth_code}
                        onChange={(e) =>
                          setResolveForm((prev) => ({
                            ...prev,
                            auth_code: e.target.value,
                          }))
                        }
                        placeholder="AUTH123"
                        className="font-mono"
                      />
                    </div>
                  )}
                </div>
              )}

              {resolveForm.resolution === "FAILED" && (
                <div className="space-y-1.5">
                  <Label htmlFor="recon-decline-code">
                    Canonical Decline Code
                  </Label>
                  <Select
                    value={resolveForm.decline_code}
                    onValueChange={(v) =>
                      setResolveForm((prev) => ({
                        ...prev,
                        decline_code: v,
                      }))
                    }
                  >
                    <SelectTrigger id="recon-decline-code" className="w-full">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {DECLINE_CODES.map((code) => (
                        <SelectItem key={code} value={code}>
                          {code}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              )}

              <div className="space-y-1.5">
                <Label htmlFor="recon-reason-note">
                  Mandatory Audit Reason Note{" "}
                  <span className="text-rose-400">*</span>
                </Label>
                <Textarea
                  id="recon-reason-note"
                  required
                  value={resolveForm.reason}
                  onChange={(e) =>
                    setResolveForm((prev) => ({
                      ...prev,
                      reason: e.target.value,
                    }))
                  }
                  placeholder="Explain verification evidence (e.g. confirmed via processor portal batch report)..."
                  rows={3}
                  data-testid="recon-reason-input"
                />
              </div>

              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setResolvingItem(null)}
                  disabled={resolveMutation.isPending}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  disabled={
                    resolveMutation.isPending ||
                    resolveForm.reason.trim().length === 0
                  }
                  data-testid="recon-resolve-submit-btn"
                >
                  {resolveMutation.isPending
                    ? "Submitting Proof..."
                    : "Submit Audited Resolution"}
                </Button>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
