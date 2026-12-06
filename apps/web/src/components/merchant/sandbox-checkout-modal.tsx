"use client";

import { useState } from "react";
import Link from "next/link";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  Copy,
  ExternalLink,
  Link2,
  Loader2,
  Sparkles,
} from "lucide-react";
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
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  createPortalSandboxCheckout,
  portalQueryKeys,
  SUPPORTED_CURRENCIES,
} from "@/components/merchant/portal-api";
import { ApiError, generateIdempotencyKey } from "@/lib/api-client";
import { parseMajorToMinor } from "@/lib/money";
import type {
  CaptureMethod,
  CreatePaymentIntentResponse,
  SupportedCurrency,
} from "@/lib/types";

interface SandboxCheckoutModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  defaultCurrency?: SupportedCurrency;
}

export function SandboxCheckoutModal({
  open,
  onOpenChange,
  defaultCurrency = "USD",
}: SandboxCheckoutModalProps) {
  const queryClient = useQueryClient();
  const [amountInput, setAmountInput] = useState("42.00");
  const [currency, setCurrency] = useState<SupportedCurrency>(defaultCurrency);
  const [captureMethod, setCaptureMethod] = useState<CaptureMethod>("AUTOMATIC");
  const [description, setDescription] = useState("Portal Sandbox Test Payment");
  const [customerEmail, setCustomerEmail] = useState("buyer@example.com");
  const [formError, setFormError] = useState<string | null>(null);
  const [createdResult, setCreatedResult] =
    useState<CreatePaymentIntentResponse | null>(null);
  const [copiedUrl, setCopiedUrl] = useState(false);
  const [idempotencyKey, setIdempotencyKey] = useState<string>(() =>
    generateIdempotencyKey()
  );

  const createMutation = useMutation({
    mutationFn: async (amountMinor: number) =>
      createPortalSandboxCheckout(
        {
          amount_minor: amountMinor,
          currency,
          capture_method: captureMethod,
          description: description.trim() || undefined,
          customer_email: customerEmail.trim() || undefined,
        },
        idempotencyKey
      ),
    onSuccess: (data) => {
      setCreatedResult(data);
      setFormError(null);
      void queryClient.invalidateQueries({ queryKey: portalQueryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: ["portal-payments"] });
      toast.success("Sandbox payment link created");
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError
          ? err.message
          : "Failed to create sandbox payment link";
      setFormError(msg);
      toast.error(msg);
    },
  });

  function handleOpenChange(nextOpen: boolean) {
    if (!nextOpen) {
      setCreatedResult(null);
      setFormError(null);
      setCopiedUrl(false);
    } else {
      setIdempotencyKey(generateIdempotencyKey());
    }
    onOpenChange(nextOpen);
  }

  function handleSubmit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    setFormError(null);

    const minor = parseMajorToMinor(amountInput, currency);
    if (minor === null || minor <= 0n) {
      setFormError(
        `Enter a valid positive amount for ${currency} (respecting decimal precision).`
      );
      return;
    }

    const numericMinor = Number(minor);
    if (!Number.isSafeInteger(numericMinor)) {
      setFormError("Amount exceeds maximum safe integer limit.");
      return;
    }

    createMutation.mutate(numericMinor);
  }

  async function handleCopyUrl() {
    if (!createdResult) return;
    const fullUrl =
      typeof window !== "undefined"
        ? `${window.location.origin}${createdResult.checkout_url}`
        : createdResult.checkout_url;
    try {
      await navigator.clipboard.writeText(fullUrl);
      setCopiedUrl(true);
      toast.success("Checkout URL copied to clipboard");
      setTimeout(() => setCopiedUrl(false), 2000);
    } catch {
      toast.error("Unable to copy URL to clipboard");
    }
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg" data-testid="sandbox-checkout-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Sparkles className="size-4 text-primary" />
            <span>Create Sandbox Payment Link</span>
          </DialogTitle>
          <DialogDescription>
            Generate an instant Hosted Checkout session to test authorization,
            3DS2 challenges, or PoP failover flows.
          </DialogDescription>
        </DialogHeader>

        {createdResult ? (
          <div className="space-y-4 py-1" data-testid="sandbox-checkout-created">
            <div className="rounded-lg border border-emerald-500/30 bg-emerald-500/8 p-3.5">
              <p className="text-xs font-medium uppercase tracking-wider text-emerald-700 dark:text-emerald-400">
                Hosted Checkout Ready
              </p>
              <p className="mt-1 font-mono text-xs break-all text-foreground">
                {createdResult.checkout_url}
              </p>
            </div>

            <div className="flex flex-wrap gap-2">
              <Button
                type="button"
                variant="outline"
                onClick={handleCopyUrl}
                className="flex-1"
              >
                {copiedUrl ? (
                  <Check className="size-4 text-emerald-500" />
                ) : (
                  <Copy className="size-4" />
                )}
                <span>{copiedUrl ? "Copied" : "Copy Checkout URL"}</span>
              </Button>
              <Button asChild className="flex-1">
                <Link
                  href={createdResult.checkout_url}
                  onClick={() => handleOpenChange(false)}
                >
                  <ExternalLink className="size-4" />
                  <span>Open Hosted Checkout</span>
                </Link>
              </Button>
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="ghost"
                asChild
                onClick={() => handleOpenChange(false)}
              >
                <Link href={`/dashboard/payments/${createdResult.intent.id}`}>
                  Inspect Payment Intent
                </Link>
              </Button>
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  setCreatedResult(null);
                  setIdempotencyKey(generateIdempotencyKey());
                }}
              >
                Create Another
              </Button>
            </DialogFooter>
          </div>
        ) : (
          <form onSubmit={handleSubmit} className="space-y-4">
            {formError && (
              <Alert variant="destructive">
                <AlertDescription>{formError}</AlertDescription>
              </Alert>
            )}

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label htmlFor="sandbox-amount">Amount</Label>
                <Input
                  id="sandbox-amount"
                  value={amountInput}
                  onChange={(e) => setAmountInput(e.target.value)}
                  placeholder="42.00"
                  className="font-mono tabular-nums"
                  required
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="sandbox-currency">Currency</Label>
                <Select
                  value={currency}
                  onValueChange={(val) => setCurrency(val as SupportedCurrency)}
                >
                  <SelectTrigger id="sandbox-currency" className="w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {SUPPORTED_CURRENCIES.map((ccy) => (
                      <SelectItem key={ccy} value={ccy}>
                        {ccy}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="sandbox-capture-method">Capture Method</Label>
              <Select
                value={captureMethod}
                onValueChange={(val) => setCaptureMethod(val as CaptureMethod)}
              >
                <SelectTrigger id="sandbox-capture-method" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="AUTOMATIC">
                    AUTOMATIC (Authorize &amp; Capture)
                  </SelectItem>
                  <SelectItem value="MANUAL">
                    MANUAL (Authorize Hold Only)
                  </SelectItem>
                </SelectContent>
              </Select>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="sandbox-email">Customer Email</Label>
              <Input
                id="sandbox-email"
                type="email"
                value={customerEmail}
                onChange={(e) => setCustomerEmail(e.target.value)}
                placeholder="buyer@example.com"
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="sandbox-description">Description</Label>
              <Input
                id="sandbox-description"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder="Order #1042"
              />
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => handleOpenChange(false)}
                disabled={createMutation.isPending}
              >
                Cancel
              </Button>
              <Button type="submit" disabled={createMutation.isPending}>
                {createMutation.isPending ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <Link2 className="size-4" />
                )}
                <span>Create Payment Link</span>
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
