"use client";

import { useRef, useState } from "react";
import Link from "next/link";
import {
  ArrowUpRight,
  Check,
  Copy,
  CreditCard,
  Loader2,
  Play,
  Sparkles,
} from "lucide-react";
import {
  API_BASE_URL,
  ApiError,
  apiFetch,
  generateIdempotencyKey,
} from "@/lib/api-client";
import { parseMajorToMinor } from "@/lib/money";
import type {
  CaptureMethod,
  CreatePaymentIntentResponse,
  SandboxCheckoutRequest,
  SupportedCurrency,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import { MAGIC_CARDS } from "@/components/public/magic-cards";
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
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

const SANDBOX_CURRENCIES: readonly SupportedCurrency[] = ["USD", "EUR", "GBP"];

export default function SandboxPage() {
  const [amountMajor, setAmountMajor] = useState("42.00");
  const [currency, setCurrency] = useState<SupportedCurrency>("USD");
  const [captureMethod, setCaptureMethod] =
    useState<CaptureMethod>("AUTOMATIC");
  const [customerEmail, setCustomerEmail] = useState("buyer@acme.test");
  const [description, setDescription] = useState("AegisPay Sandbox Demo Order");

  const [isSubmitting, setIsSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [result, setResult] = useState<CreatePaymentIntentResponse | null>(
    null
  );
  const [copiedCurl, setCopiedCurl] = useState(false);

  const idempotencyKeyRef = useRef<string>(generateIdempotencyKey());

  const resetIdempotency = () => {
    idempotencyKeyRef.current = generateIdempotencyKey();
  };

  async function handleCreateIntent(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setErrorMessage(null);

    const parsedMinor = parseMajorToMinor(amountMajor, currency);
    if (parsedMinor === null || parsedMinor <= 0n) {
      setErrorMessage(
        `Enter a valid positive amount for ${currency} (e.g. 42.00).`
      );
      return;
    }

    if (parsedMinor > BigInt(Number.MAX_SAFE_INTEGER)) {
      setErrorMessage("Amount exceeds supported integer range.");
      return;
    }

    const payload: SandboxCheckoutRequest = {
      amount_minor: Number(parsedMinor),
      currency,
      capture_method: captureMethod,
      customer_email: customerEmail.trim() || undefined,
      description: description.trim() || undefined,
    };

    setIsSubmitting(true);
    try {
      const response = await apiFetch<CreatePaymentIntentResponse>(
        "/v1/public/sandbox/checkout",
        {
          method: "POST",
          body: payload,
          idempotencyKey: idempotencyKeyRef.current,
        }
      );
      setResult(response);
      resetIdempotency();
    } catch (err) {
      if (err instanceof ApiError) {
        setErrorMessage(err.message);
      } else if (err instanceof Error) {
        setErrorMessage(err.message);
      } else {
        setErrorMessage("Failed to create sandbox PaymentIntent.");
      }
    } finally {
      setIsSubmitting(false);
    }
  }

  const curlSnippet = result
    ? `curl -sS -X POST "${API_BASE_URL}/v1/payment_intents/${result.intent.id}/confirm" \\
  -H "Content-Type: application/json" \\
  -H "Idempotency-Key: $(uuidgen)" \\
  -d '{
    "client_secret": "${result.client_secret}",
    "token_id": "<tok_from_vault_proxy>",
    "bin": "424242",
    "last4": "4242",
    "brand": "VISA",
    "exp_month": 12,
    "exp_year": 2029
  }'`
    : `curl -sS -X POST "${API_BASE_URL}/v1/public/sandbox/checkout" \\
  -H "Content-Type: application/json" \\
  -d '{
    "amount_minor": 4200,
    "currency": "${currency}",
    "capture_method": "${captureMethod}",
    "customer_email": "${customerEmail || "buyer@acme.test"}",
    "description": "${description || "AegisPay Sandbox Demo Order"}"
  }'`;

  async function handleCopyCurl() {
    try {
      await navigator.clipboard.writeText(curlSnippet);
      setCopiedCurl(true);
      window.setTimeout(() => setCopiedCurl(false), 2000);
    } catch {
      // Clipboard API unavailable in restricted contexts.
    }
  }

  return (
    <div className="mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8 lg:py-12">
      <div className="max-w-2xl space-y-2">
        <Badge
          variant="outline"
          className="gap-1.5 border-primary/30 bg-primary/10 text-primary"
        >
          <Sparkles className="size-3.5" aria-hidden="true" />
          Interactive Sandbox Playground
        </Badge>
        <h1 className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
          Create a Live Sandbox PaymentIntent
        </h1>
        <p className="text-sm text-muted-foreground sm:text-base">
          Configure an order below to mint a real PaymentIntent against the
          seeded Demo Merchant, then open the PCI-isolated Hosted Checkout in one
          click.
        </p>
      </div>

      <div className="mt-8 grid grid-cols-1 gap-6 lg:grid-cols-12">
        <Card className="lg:col-span-6">
          <CardHeader>
            <CardTitle>Order Configuration</CardTitle>
            <CardDescription>
              Major amounts are converted strictly via integer BigInt string math
              before calling <code className="font-mono">POST /v1/public/sandbox/checkout</code>.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <form onSubmit={handleCreateIntent} className="space-y-4">
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="sandbox-amount">Amount ({currency})</Label>
                  <Input
                    id="sandbox-amount"
                    data-testid="sandbox-amount-input"
                    type="text"
                    inputMode="decimal"
                    value={amountMajor}
                    onChange={(e) => {
                      setAmountMajor(e.target.value);
                      resetIdempotency();
                    }}
                    placeholder="42.00"
                    className="font-mono tabular-nums"
                    required
                  />
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="sandbox-currency">Currency</Label>
                  <Select
                    value={currency}
                    onValueChange={(value) => {
                      setCurrency(value as SupportedCurrency);
                      resetIdempotency();
                    }}
                  >
                    <SelectTrigger
                      id="sandbox-currency"
                      data-testid="sandbox-currency-select"
                      className="w-full"
                    >
                      <SelectValue placeholder="Currency" />
                    </SelectTrigger>
                    <SelectContent>
                      {SANDBOX_CURRENCIES.map((code) => (
                        <SelectItem key={code} value={code}>
                          {code}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="sandbox-capture">Capture Method</Label>
                <Select
                  value={captureMethod}
                  onValueChange={(value) => {
                    setCaptureMethod(value as CaptureMethod);
                    resetIdempotency();
                  }}
                >
                  <SelectTrigger
                    id="sandbox-capture"
                    data-testid="sandbox-capture-select"
                    className="w-full"
                  >
                    <SelectValue placeholder="Capture Method" />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="AUTOMATIC">
                      AUTOMATIC — Authorize &amp; Immediate Capture
                    </SelectItem>
                    <SelectItem value="MANUAL">
                      MANUAL — Authorize Hold Only (Capture Later)
                    </SelectItem>
                  </SelectContent>
                </Select>
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="sandbox-email">Customer Email</Label>
                <Input
                  id="sandbox-email"
                  data-testid="sandbox-email-input"
                  type="email"
                  value={customerEmail}
                  onChange={(e) => {
                    setCustomerEmail(e.target.value);
                    resetIdempotency();
                  }}
                  placeholder="buyer@acme.test"
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="sandbox-description">Order Description</Label>
                <Input
                  id="sandbox-description"
                  data-testid="sandbox-description-input"
                  type="text"
                  value={description}
                  onChange={(e) => {
                    setDescription(e.target.value);
                    resetIdempotency();
                  }}
                  placeholder="AegisPay Sandbox Demo Order"
                />
              </div>

              {errorMessage && (
                <Alert variant="destructive" data-testid="sandbox-error-alert">
                  <AlertTitle>Unable to create PaymentIntent</AlertTitle>
                  <AlertDescription>{errorMessage}</AlertDescription>
                </Alert>
              )}

              <Button
                type="submit"
                size="lg"
                className="w-full"
                disabled={isSubmitting}
                data-testid="sandbox-create-button"
              >
                {isSubmitting ? (
                  <>
                    <Loader2 className="size-4 animate-spin" aria-hidden="true" />
                    Creating PaymentIntent...
                  </>
                ) : (
                  <>
                    <Play className="size-4" aria-hidden="true" />
                    Create Payment Intent
                  </>
                )}
              </Button>
            </form>
          </CardContent>
        </Card>

        <div className="space-y-6 lg:col-span-6">
          <Card>
            <CardHeader>
              <CardTitle>Created PaymentIntent</CardTitle>
              <CardDescription>
                {result
                  ? "Ready for Hosted Checkout tokenization & PoP routing."
                  : "Submit the form to generate a PaymentIntent and checkout link."}
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-4">
              {result ? (
                <div
                  className="space-y-4 rounded-xl border border-emerald-500/25 bg-emerald-500/5 p-4"
                  data-testid="sandbox-result-card"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <PaymentStateBadge status={result.intent.status} />
                    <MoneyDisplay
                      amountMinor={result.intent.amount_minor}
                      currency={result.intent.currency}
                      includeCode
                      className="text-xl font-bold text-foreground"
                    />
                  </div>

                  <dl className="grid grid-cols-1 gap-2 text-xs sm:grid-cols-2">
                    <div className="rounded-lg border border-border/70 bg-background px-3 py-2">
                      <dt className="text-muted-foreground">Intent ID</dt>
                      <dd
                        className="mt-0.5 truncate font-mono font-medium text-foreground"
                        data-testid="sandbox-intent-id"
                      >
                        {result.intent.id}
                      </dd>
                    </div>
                    <div className="rounded-lg border border-border/70 bg-background px-3 py-2">
                      <dt className="text-muted-foreground">Capture Mode</dt>
                      <dd className="mt-0.5 font-mono font-medium text-foreground">
                        {result.intent.capture_method}
                      </dd>
                    </div>
                  </dl>

                  <Button
                    asChild
                    size="lg"
                    className="w-full"
                    data-testid="open-hosted-checkout"
                  >
                    <Link href={result.checkout_url}>
                      Open Hosted Checkout
                      <ArrowUpRight className="size-4" aria-hidden="true" />
                    </Link>
                  </Button>
                </div>
              ) : (
                <div className="rounded-xl border border-dashed border-border p-6 text-center text-sm text-muted-foreground">
                  No PaymentIntent created yet. Click{" "}
                  <span className="font-medium text-foreground">
                    Create Payment Intent
                  </span>{" "}
                  to mint a live sandbox checkout session.
                </div>
              )}

              <div className="space-y-2">
                <div className="flex items-center justify-between">
                  <span className="font-mono text-xs font-medium text-muted-foreground">
                    {result ? "Confirm via API (with vault token)" : "cURL Request Preview"}
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    onClick={() => {
                      void handleCopyCurl();
                    }}
                    aria-label="Copy cURL command"
                  >
                    {copiedCurl ? (
                      <>
                        <Check className="size-3 text-emerald-500" />
                        Copied
                      </>
                    ) : (
                      <>
                        <Copy className="size-3" />
                        Copy cURL
                      </>
                    )}
                  </Button>
                </div>
                <pre className="overflow-x-auto rounded-lg border border-border bg-zinc-950 p-3.5 font-mono text-[11px] leading-relaxed text-zinc-100">
                  <code>{curlSnippet}</code>
                </pre>
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader className="pb-2">
              <div className="flex items-center gap-2">
                <CreditCard className="size-4 text-primary" aria-hidden="true" />
                <CardTitle className="text-base">
                  Luhn-Valid Sandbox Magic Cards
                </CardTitle>
              </div>
              <CardDescription>
                One-click fill buttons are also built into Hosted Checkout.
              </CardDescription>
            </CardHeader>
            <CardContent className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              {MAGIC_CARDS.map((card) => (
                <div
                  key={card.shortId}
                  className="rounded-lg border border-border/80 bg-muted/30 p-2.5 text-xs"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-semibold text-foreground">
                      {card.label}
                    </span>
                    <span className="font-mono text-[11px] text-primary">
                      {card.expectedStatus}
                    </span>
                  </div>
                  <p className="mt-1 font-mono text-xs text-muted-foreground tabular-nums">
                    {card.formattedPan}
                  </p>
                </div>
              ))}
            </CardContent>
          </Card>
        </div>
      </div>
    </div>
  );
}
