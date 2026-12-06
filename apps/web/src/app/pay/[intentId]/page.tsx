"use client";

import { Suspense, useRef } from "react";
import Link from "next/link";
import { useParams, useSearchParams } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowLeft,
  Building2,
  CreditCard,
  Loader2,
  RotateCcw,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import { ApiError, apiFetch } from "@/lib/api-client";
import type {
  ConfirmPaymentIntentResponse,
  PublicCheckoutIntent,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import { PaymentReceipt } from "@/components/checkout/payment-receipt";
import { PendingReconView } from "@/components/checkout/pending-recon-view";
import { SandboxCardsDrawer } from "@/components/checkout/sandbox-cards-drawer";
import { ThreeDsModal } from "@/components/checkout/three-ds-modal";
import {
  VaultCardForm,
  type VaultCardFormHandle,
} from "@/components/checkout/vault-card-form";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Separator } from "@/components/ui/separator";

function mergeConfirmedIntent(
  prev: PublicCheckoutIntent | undefined,
  confirmRes: ConfirmPaymentIntentResponse
): PublicCheckoutIntent | undefined {
  if (!prev) {
    return undefined;
  }
  const latestAuthCode =
    [...confirmRes.attempts]
      .reverse()
      .find((attempt) => attempt.auth_code !== null)?.auth_code ??
    prev.auth_code;

  return {
    ...prev,
    status: confirmRes.intent.status,
    card_brand: confirmRes.intent.card?.brand ?? prev.card_brand,
    card_last4: confirmRes.intent.card?.last4 ?? prev.card_last4,
    auth_code: latestAuthCode,
    next_action: confirmRes.intent.next_action,
    three_ds_required: confirmRes.intent.status === "REQUIRES_ACTION",
    failure_code: confirmRes.intent.failure_code,
    failure_message: confirmRes.intent.failure_message,
  };
}

function HostedCheckoutClient() {
  const params = useParams<{ intentId: string }>();
  const searchParams = useSearchParams();
  const queryClient = useQueryClient();
  const formRef = useRef<VaultCardFormHandle | null>(null);

  const intentId = params?.intentId ?? "";
  const clientSecret = searchParams.get("secret") ?? "";

  const queryKey = ["checkout", intentId, clientSecret] as const;

  const { data, isLoading, isError, error } = useQuery({
    queryKey,
    enabled: Boolean(intentId && clientSecret),
    queryFn: () =>
      apiFetch<PublicCheckoutIntent>(
        `/v1/checkout/${encodeURIComponent(intentId)}?client_secret=${encodeURIComponent(clientSecret)}`
      ),
    refetchInterval: (query) => {
      const current = query.state.data;
      if (
        current?.status === "UNKNOWN_PENDING_RECON" ||
        current?.status === "AUTHORIZING"
      ) {
        return 1_500;
      }
      return false;
    },
    retry: 1,
  });

  function handleConfirmResponse(confirmRes: ConfirmPaymentIntentResponse) {
    queryClient.setQueryData<PublicCheckoutIntent | undefined>(
      queryKey,
      (prev) => mergeConfirmedIntent(prev, confirmRes)
    );
    void queryClient.invalidateQueries({ queryKey });
  }

  if (!intentId || !clientSecret) {
    return (
      <div className="mx-auto max-w-xl px-4 py-14 sm:px-6">
        <Alert variant="destructive" data-testid="checkout-missing-secret">
          <AlertTriangle className="size-4" />
          <AlertTitle>Invalid Hosted Checkout Link</AlertTitle>
          <AlertDescription className="space-y-3 pt-1">
            <p>
              This checkout URL is missing a valid{" "}
              <code className="font-mono">secret</code> parameter. Checkout
              sessions require a cryptographic{" "}
              <code className="font-mono">client_secret</code>.
            </p>
            <Button asChild size="sm" variant="outline">
              <Link href="/sandbox">
                <ArrowLeft className="size-3.5" />
                Create Sandbox Checkout
              </Link>
            </Button>
          </AlertDescription>
        </Alert>
      </div>
    );
  }

  if (isLoading) {
    return (
      <div className="mx-auto flex max-w-5xl items-center justify-center px-4 py-20">
        <div className="flex items-center gap-2.5 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin text-primary" aria-hidden="true" />
          Loading encrypted checkout session...
        </div>
      </div>
    );
  }

  if (isError || !data) {
    const message =
      error instanceof ApiError
        ? error.message
        : error instanceof Error
          ? error.message
          : "Checkout session could not be loaded.";

    return (
      <div className="mx-auto max-w-xl px-4 py-14 sm:px-6">
        <Alert variant="destructive" data-testid="checkout-load-error">
          <AlertTriangle className="size-4" />
          <AlertTitle>Unable to load PaymentIntent</AlertTitle>
          <AlertDescription className="space-y-3 pt-1">
            <p>{message}</p>
            <Button asChild size="sm" variant="outline">
              <Link href="/sandbox">
                <ArrowLeft className="size-3.5" />
                Return to Sandbox
              </Link>
            </Button>
          </AlertDescription>
        </Alert>
      </div>
    );
  }

  const isSuccessTerminal =
    data.status === "CAPTURED" ||
    data.status === "PARTIALLY_CAPTURED" ||
    data.status === "AUTHORIZED";
  const isPendingRecon = data.status === "UNKNOWN_PENDING_RECON";
  const isFailed = data.status === "FAILED";
  const isRequiresAction = data.status === "REQUIRES_ACTION";
  const isOtherTerminal =
    data.status === "VOIDED" ||
    data.status === "REFUNDED" ||
    data.status === "PARTIALLY_REFUNDED";

  return (
    <div className="mx-auto max-w-5xl px-4 py-8 sm:px-6 lg:py-12">
      <div className="grid grid-cols-1 gap-6 lg:grid-cols-12 lg:items-start">
        {/* Left Pane: Merchant Order Summary */}
        <Card className="lg:col-span-5">
          <CardHeader className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span className="flex size-8 items-center justify-center rounded-lg border border-border bg-muted text-foreground">
                  <Building2 className="size-4" aria-hidden="true" />
                </span>
                <div>
                  <p
                    className="text-sm font-semibold text-foreground"
                    data-testid="checkout-merchant-name"
                  >
                    {data.merchant_name}
                  </p>
                  <p className="font-mono text-[10px] uppercase tracking-wider text-muted-foreground">
                    {data.environment} mode
                  </p>
                </div>
              </div>
              <PaymentStateBadge status={data.status} />
            </div>

            <Separator />

            <div className="space-y-1">
              <p className="text-xs text-muted-foreground">Amount Due</p>
              <div className="flex flex-wrap items-baseline gap-2">
                <MoneyDisplay
                  amountMinor={data.amount_minor}
                  currency={data.currency}
                  className="text-3xl font-bold text-foreground sm:text-4xl"
                />
                <Badge
                  variant="outline"
                  className="font-mono text-xs"
                  data-testid="checkout-currency-badge"
                >
                  {data.currency}
                </Badge>
              </div>
            </div>
          </CardHeader>

          <CardContent className="space-y-4">
            <div className="rounded-lg border border-border/80 bg-muted/30 p-3 text-xs">
              <p className="text-muted-foreground">Order Description</p>
              <p className="mt-0.5 font-medium text-foreground">
                {data.description ?? "AegisPay Checkout Order"}
              </p>
            </div>

            <dl className="space-y-2 text-xs">
              <div className="flex items-center justify-between gap-3">
                <dt className="text-muted-foreground">Intent Reference</dt>
                <dd
                  className="max-w-[200px] truncate font-mono text-foreground"
                  data-testid="checkout-intent-id"
                >
                  {data.id}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-3">
                <dt className="text-muted-foreground">Capture Method</dt>
                <dd className="font-mono text-foreground">
                  {data.capture_method}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-3">
                <dt className="text-muted-foreground">Expires</dt>
                <dd className="font-mono text-foreground tabular-nums">
                  {new Date(data.expires_at).toLocaleTimeString()}
                </dd>
              </div>
            </dl>

            <div className="flex items-center gap-2 rounded-lg border border-emerald-500/20 bg-emerald-500/5 px-3 py-2 text-[11px] text-emerald-700 dark:text-emerald-400">
              <ShieldCheck className="size-4 shrink-0" aria-hidden="true" />
              <span>
                Raw card data is encrypted by <code className="font-mono">vault-proxy</code>{" "}
                and never touches Core API.
              </span>
            </div>
          </CardContent>
        </Card>

        {/* Right Pane: Active Payment State */}
        <div className="space-y-4 lg:col-span-7">
          {isSuccessTerminal && <PaymentReceipt intent={data} />}

          {isPendingRecon && <PendingReconView intent={data} />}

          {isFailed && (
            <Card
              className="border-rose-500/35 bg-rose-500/5"
              data-testid="checkout-decline-banner"
            >
              <CardHeader>
                <div className="flex items-center gap-2.5 text-rose-700 dark:text-rose-400">
                  <XCircle className="size-5 shrink-0" aria-hidden="true" />
                  <CardTitle className="text-lg">Payment Declined</CardTitle>
                </div>
              </CardHeader>
              <CardContent className="space-y-4 text-sm">
                <div className="rounded-lg border border-rose-500/25 bg-background p-3.5 space-y-1.5">
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="text-muted-foreground">Decline Code</span>
                    <span
                      className="font-mono font-semibold text-rose-700 dark:text-rose-400"
                      data-testid="checkout-failure-code"
                    >
                      {data.failure_code ?? "DECLINED"}
                    </span>
                  </div>
                  <p
                    className="text-xs text-foreground"
                    data-testid="checkout-failure-message"
                  >
                    {data.failure_message ??
                      "The issuing bank declined this transaction."}
                  </p>
                </div>

                <p className="text-xs text-muted-foreground">
                  This PaymentIntent reached a terminal{" "}
                  <code className="font-mono">FAILED</code> state in the
                  typestate FSM. Create a fresh PaymentIntent to test another
                  scenario.
                </p>

                <Button asChild size="lg" className="w-full">
                  <Link href="/sandbox">
                    <RotateCcw className="size-4" aria-hidden="true" />
                    Start New Sandbox Payment
                  </Link>
                </Button>
              </CardContent>
            </Card>
          )}

          {isOtherTerminal && (
            <Card>
              <CardHeader>
                <div className="flex items-center justify-between gap-2">
                  <CardTitle>PaymentIntent Status</CardTitle>
                  <PaymentStateBadge status={data.status} />
                </div>
              </CardHeader>
              <CardContent className="space-y-4 text-sm text-muted-foreground">
                <p>
                  This PaymentIntent is currently in state{" "}
                  <code className="font-mono text-foreground">{data.status}</code>.
                </p>
                <Button asChild variant="outline">
                  <Link href="/sandbox">Create New Sandbox Checkout</Link>
                </Button>
              </CardContent>
            </Card>
          )}

          {!isSuccessTerminal &&
            !isPendingRecon &&
            !isFailed &&
            !isOtherTerminal && (
              <>
                <Card>
                  <CardHeader>
                    <div className="flex items-center gap-2">
                      <CreditCard
                        className="size-4 text-primary"
                        aria-hidden="true"
                      />
                      <CardTitle className="text-lg">
                        Pay with Card
                      </CardTitle>
                    </div>
                  </CardHeader>
                  <CardContent>
                    <VaultCardForm
                      ref={formRef}
                      intentId={data.id}
                      clientSecret={clientSecret}
                      amountMinor={data.amount_minor}
                      currency={data.currency}
                      disabled={isRequiresAction}
                      onConfirmed={handleConfirmResponse}
                    />
                  </CardContent>
                </Card>

                {data.environment === "sandbox" && (
                  <SandboxCardsDrawer
                    disabled={isRequiresAction}
                    onSelectCard={(card) => {
                      formRef.current?.fillMagicCard(card);
                    }}
                  />
                )}
              </>
            )}
        </div>
      </div>

      {/* 3DS2 ACS Challenge Modal */}
      <ThreeDsModal
        open={isRequiresAction}
        intentId={data.id}
        clientSecret={clientSecret}
        merchantName={data.merchant_name}
        amountMinor={data.amount_minor}
        currency={data.currency}
        onCompleted={handleConfirmResponse}
      />
    </div>
  );
}

export default function HostedCheckoutPage() {
  return (
    <Suspense
      fallback={
        <div className="mx-auto flex max-w-5xl items-center justify-center px-4 py-20 text-sm text-muted-foreground">
          Initializing Hosted Checkout...
        </div>
      }
    >
      <HostedCheckoutClient />
    </Suspense>
  );
}
