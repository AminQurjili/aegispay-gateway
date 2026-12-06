"use client";

import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Ban, CheckCircle2, Loader2, RotateCcw } from "lucide-react";
import { toast } from "sonner";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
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
import { MoneyDisplay } from "@/components/money/money-display";
import {
  capturePortalPayment,
  createPortalRefund,
  formatMinorToEditableDecimal,
  portalQueryKeys,
  voidPortalPayment,
} from "@/components/merchant/portal-api";
import { ApiError, generateIdempotencyKey } from "@/lib/api-client";
import { parseMajorToMinor } from "@/lib/money";
import type { PaymentIntent } from "@/lib/types";

function invalidateFinancialQueries(
  queryClient: ReturnType<typeof useQueryClient>,
  intentId: string
) {
  void queryClient.invalidateQueries({ queryKey: portalQueryKeys.overview });
  void queryClient.invalidateQueries({ queryKey: ["portal-payments"] });
  void queryClient.invalidateQueries({
    queryKey: portalQueryKeys.payment(intentId),
  });
  void queryClient.invalidateQueries({ queryKey: portalQueryKeys.balances });
  void queryClient.invalidateQueries({ queryKey: ["portal-ledger"] });
}

interface ActionDialogProps {
  intent: PaymentIntent;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function CapturePaymentDialog({
  intent,
  open,
  onOpenChange,
}: ActionDialogProps) {
  const queryClient = useQueryClient();
  const remainingMinor = Math.max(
    0,
    intent.authorized_minor - intent.captured_minor
  );

  const [amountInput, setAmountInput] = useState<string>(() =>
    formatMinorToEditableDecimal(remainingMinor, intent.currency)
  );
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [idempotencyKey, setIdempotencyKey] = useState<string>(() =>
    generateIdempotencyKey()
  );

  const captureMutation = useMutation({
    mutationFn: (amountMinor: number) =>
      capturePortalPayment(
        intent.id,
        { amount_minor: amountMinor },
        idempotencyKey
      ),
    onSuccess: () => {
      invalidateFinancialQueries(queryClient, intent.id);
      toast.success("Payment captured successfully");
      onOpenChange(false);
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to capture payment";
      setErrorMsg(msg);
      toast.error(msg);
    },
  });

  function handleOpenChange(nextOpen: boolean) {
    if (nextOpen) {
      setAmountInput(
        formatMinorToEditableDecimal(remainingMinor, intent.currency)
      );
      setErrorMsg(null);
      setIdempotencyKey(generateIdempotencyKey());
    } else if (!captureMutation.isPending) {
      setErrorMsg(null);
    }
    onOpenChange(nextOpen);
  }

  function handleSubmit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    setErrorMsg(null);

    const parsed = parseMajorToMinor(amountInput, intent.currency);
    if (parsed === null || parsed <= 0n) {
      setErrorMsg(`Enter a valid positive ${intent.currency} amount.`);
      return;
    }
    if (parsed > BigInt(remainingMinor)) {
      setErrorMsg(
        `Capture amount cannot exceed remaining authorized hold (${formatMinorToEditableDecimal(remainingMinor, intent.currency)} ${intent.currency}).`
      );
      return;
    }
    const numeric = Number(parsed);
    if (!Number.isSafeInteger(numeric)) {
      setErrorMsg("Amount exceeds safe integer bounds.");
      return;
    }

    captureMutation.mutate(numeric);
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-md" data-testid="capture-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <CheckCircle2 className="size-4 text-emerald-500" />
            <span>Capture Authorized Funds</span>
          </DialogTitle>
          <DialogDescription>
            Confirm capture against authorized hold. Remaining capturable:{" "}
            <MoneyDisplay
              amountMinor={remainingMinor}
              currency={intent.currency}
              includeCode
              className="font-semibold text-foreground"
            />
            .
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="space-y-4">
          {errorMsg && (
            <Alert variant="destructive">
              <AlertDescription>{errorMsg}</AlertDescription>
            </Alert>
          )}

          <div className="space-y-1.5">
            <Label htmlFor="capture-amount-input">
              Capture Amount ({intent.currency})
            </Label>
            <Input
              id="capture-amount-input"
              data-testid="capture-amount-input"
              value={amountInput}
              onChange={(e) => setAmountInput(e.target.value)}
              className="font-mono tabular-nums"
              required
              disabled={captureMutation.isPending}
            />
          </div>

          <p className="font-mono text-[11px] text-muted-foreground">
            Idempotency-Key: {idempotencyKey}
          </p>

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => handleOpenChange(false)}
              disabled={captureMutation.isPending}
            >
              Cancel
            </Button>
            <Button
              type="submit"
              disabled={captureMutation.isPending}
              data-testid="confirm-capture-btn"
            >
              {captureMutation.isPending && (
                <Loader2 className="size-4 animate-spin" />
              )}
              <span>
                {captureMutation.isPending ? "Capturing..." : "Confirm Capture"}
              </span>
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function VoidPaymentDialog({
  intent,
  open,
  onOpenChange,
}: ActionDialogProps) {
  const queryClient = useQueryClient();
  const [reason, setReason] = useState("");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [idempotencyKey, setIdempotencyKey] = useState<string>(() =>
    generateIdempotencyKey()
  );

  const voidMutation = useMutation({
    mutationFn: () =>
      voidPortalPayment(
        intent.id,
        { reason: reason.trim() || undefined },
        idempotencyKey
      ),
    onSuccess: () => {
      invalidateFinancialQueries(queryClient, intent.id);
      toast.success("Authorization voided");
      onOpenChange(false);
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to void payment";
      setErrorMsg(msg);
      toast.error(msg);
    },
  });

  function handleOpenChange(nextOpen: boolean) {
    if (nextOpen) {
      setReason("");
      setErrorMsg(null);
      setIdempotencyKey(generateIdempotencyKey());
    } else if (!voidMutation.isPending) {
      setErrorMsg(null);
    }
    onOpenChange(nextOpen);
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-md" data-testid="void-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Ban className="size-4 text-destructive" />
            <span>Void Payment Intent</span>
          </DialogTitle>
          <DialogDescription>
            This releases the full{" "}
            <MoneyDisplay
              amountMinor={
                intent.authorized_minor > 0
                  ? intent.authorized_minor
                  : intent.amount_minor
              }
              currency={intent.currency}
              includeCode
              className="font-semibold text-foreground"
            />{" "}
            authorization hold back to the cardholder. This action cannot be
            undone.
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          {errorMsg && (
            <Alert variant="destructive">
              <AlertDescription>{errorMsg}</AlertDescription>
            </Alert>
          )}

          <div className="space-y-1.5">
            <Label htmlFor="void-reason-input">Reason (optional)</Label>
            <Input
              id="void-reason-input"
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              placeholder="Customer canceled order"
              disabled={voidMutation.isPending}
            />
          </div>

          <p className="font-mono text-[11px] text-muted-foreground">
            Idempotency-Key: {idempotencyKey}
          </p>

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => handleOpenChange(false)}
              disabled={voidMutation.isPending}
            >
              Keep Authorization
            </Button>
            <Button
              type="button"
              variant="destructive"
              onClick={() => voidMutation.mutate()}
              disabled={voidMutation.isPending}
              data-testid="confirm-void-btn"
            >
              {voidMutation.isPending && (
                <Loader2 className="size-4 animate-spin" />
              )}
              <span>{voidMutation.isPending ? "Voiding..." : "Confirm Void"}</span>
            </Button>
          </DialogFooter>
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function RefundPaymentDialog({
  intent,
  open,
  onOpenChange,
}: ActionDialogProps) {
  const queryClient = useQueryClient();
  const refundableMinor = Math.max(
    0,
    intent.captured_minor - intent.refunded_minor
  );

  const [amountInput, setAmountInput] = useState<string>(() =>
    formatMinorToEditableDecimal(refundableMinor, intent.currency)
  );
  const [reason, setReason] = useState("");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [idempotencyKey, setIdempotencyKey] = useState<string>(() =>
    generateIdempotencyKey()
  );

  const refundMutation = useMutation({
    mutationFn: (amountMinor: number) =>
      createPortalRefund(
        {
          payment_intent_id: intent.id,
          amount_minor: amountMinor,
          reason: reason.trim() || undefined,
        },
        idempotencyKey
      ),
    onSuccess: () => {
      invalidateFinancialQueries(queryClient, intent.id);
      toast.success("Refund processed successfully");
      onOpenChange(false);
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to process refund";
      setErrorMsg(msg);
      toast.error(msg);
    },
  });

  function handleOpenChange(nextOpen: boolean) {
    if (nextOpen) {
      setAmountInput(
        formatMinorToEditableDecimal(refundableMinor, intent.currency)
      );
      setReason("");
      setErrorMsg(null);
      setIdempotencyKey(generateIdempotencyKey());
    } else if (!refundMutation.isPending) {
      setErrorMsg(null);
    }
    onOpenChange(nextOpen);
  }

  function handleSubmit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    setErrorMsg(null);

    const parsed = parseMajorToMinor(amountInput, intent.currency);
    if (parsed === null || parsed <= 0n) {
      setErrorMsg(`Enter a valid positive ${intent.currency} refund amount.`);
      return;
    }
    if (parsed > BigInt(refundableMinor)) {
      setErrorMsg(
        `Refund amount cannot exceed remaining captured balance (${formatMinorToEditableDecimal(refundableMinor, intent.currency)} ${intent.currency}).`
      );
      return;
    }

    const numeric = Number(parsed);
    if (!Number.isSafeInteger(numeric)) {
      setErrorMsg("Amount exceeds safe integer bounds.");
      return;
    }

    refundMutation.mutate(numeric);
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-md" data-testid="refund-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <RotateCcw className="size-4 text-violet-500" />
            <span>Issue Refund</span>
          </DialogTitle>
          <DialogDescription>
            Submit a full or partial refund. Remaining refundable:{" "}
            <MoneyDisplay
              amountMinor={refundableMinor}
              currency={intent.currency}
              includeCode
              className="font-semibold text-foreground"
            />
            .
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="space-y-4">
          {errorMsg && (
            <Alert variant="destructive">
              <AlertDescription>{errorMsg}</AlertDescription>
            </Alert>
          )}

          <div className="space-y-1.5">
            <Label htmlFor="refund-amount-input">
              Refund Amount ({intent.currency})
            </Label>
            <Input
              id="refund-amount-input"
              data-testid="refund-amount-input"
              value={amountInput}
              onChange={(e) => setAmountInput(e.target.value)}
              className="font-mono tabular-nums"
              required
              disabled={refundMutation.isPending}
            />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="refund-reason-input">Reason (optional)</Label>
            <Input
              id="refund-reason-input"
              data-testid="refund-reason-input"
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              placeholder="Partial return / goodwill credit"
              disabled={refundMutation.isPending}
            />
          </div>

          <p className="font-mono text-[11px] text-muted-foreground">
            Idempotency-Key: {idempotencyKey}
          </p>

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => handleOpenChange(false)}
              disabled={refundMutation.isPending}
            >
              Cancel
            </Button>
            <Button
              type="submit"
              disabled={refundMutation.isPending}
              data-testid="confirm-refund-btn"
            >
              {refundMutation.isPending && (
                <Loader2 className="size-4 animate-spin" />
              )}
              <span>
                {refundMutation.isPending ? "Refunding..." : "Confirm Refund"}
              </span>
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
