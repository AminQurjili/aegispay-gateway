"use client";

import { useImperativeHandle, useRef, useState, type Ref } from "react";
import { CheckCircle2, CreditCard, Loader2, Lock } from "lucide-react";
import {
  ApiError,
  apiFetch,
  generateIdempotencyKey,
  vaultTokenize,
} from "@/lib/api-client";
import type {
  CardBrand,
  ConfirmPaymentIntentResponse,
  SupportedCurrency,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import type { MagicCardPreset } from "@/components/public/magic-cards";
import {
  detectCardBrand,
  formatExpiryInput,
  formatPanGroups,
  getBrandDisplayLabel,
  parseExpiry,
  stripDigits,
  validateLuhn,
} from "@/components/checkout/card-utils";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { cn } from "@/lib/utils";

export interface VaultCardFormHandle {
  fillMagicCard: (card: MagicCardPreset) => void;
}

export interface VaultCardFormProps {
  ref?: Ref<VaultCardFormHandle>;
  intentId: string;
  clientSecret: string;
  amountMinor: number;
  currency: SupportedCurrency;
  disabled?: boolean;
  onConfirmed: (response: ConfirmPaymentIntentResponse) => void;
}

function CardBrandIndicator({ brand }: { brand: CardBrand }) {
  const label = getBrandDisplayLabel(brand);
  const pillStyle =
    brand === "VISA"
      ? "border-sky-500/30 bg-sky-500/12 text-sky-700 dark:text-sky-300"
      : brand === "MASTERCARD"
        ? "border-orange-500/30 bg-orange-500/12 text-orange-700 dark:text-orange-300"
        : brand === "AMEX"
          ? "border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
          : brand === "DISCOVER"
            ? "border-violet-500/30 bg-violet-500/12 text-violet-700 dark:text-violet-300"
            : "border-border bg-muted text-muted-foreground";

  return (
    <Badge
      variant="outline"
      className={cn("font-mono text-[10px] uppercase", pillStyle)}
      data-testid="checkout-brand-badge"
    >
      {brand === "UNKNOWN" ? "CARD" : label}
    </Badge>
  );
}

export function VaultCardForm({
  ref,
  intentId,
  clientSecret,
  amountMinor,
  currency,
  disabled = false,
  onConfirmed,
}: VaultCardFormProps) {
  const [cardholderName, setCardholderName] = useState("Jane Doe");
  const [panInput, setPanInput] = useState("");
  const [expiryInput, setExpiryInput] = useState("");
  const [cvcInput, setCvcInput] = useState("");
  const [emailInput, setEmailInput] = useState("buyer@acme.test");

  const [isSubmitting, setIsSubmitting] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [panTouched, setPanTouched] = useState(false);

  const idempotencyKeyRef = useRef<string>(generateIdempotencyKey());

  const resetIdempotencyKey = () => {
    idempotencyKeyRef.current = generateIdempotencyKey();
  };

  useImperativeHandle(
    ref,
    () => ({
      fillMagicCard(card: MagicCardPreset) {
        setPanInput(card.formattedPan);
        setExpiryInput(card.expiry);
        setCvcInput(card.cvc);
        setCardholderName("AegisPay Sandbox Tester");
        setFormError(null);
        setPanTouched(true);
        resetIdempotencyKey();
      },
    }),
    []
  );

  const panDigits = stripDigits(panInput);
  const detectedBrand = detectCardBrand(panDigits);
  const isLuhnValid = panDigits.length >= 13 && validateLuhn(panDigits);
  const showLuhnError = panTouched && panDigits.length > 0 && !isLuhnValid;

  function handlePanChange(rawValue: string) {
    const digits = stripDigits(rawValue);
    const brand = detectCardBrand(digits);
    setPanInput(formatPanGroups(digits, brand));
    setFormError(null);
    resetIdempotencyKey();
  }

  function handleExpiryChange(rawValue: string) {
    setExpiryInput(formatExpiryInput(rawValue));
    setFormError(null);
    resetIdempotencyKey();
  }

  function handleCvcChange(rawValue: string) {
    const maxLen = detectedBrand === "AMEX" ? 4 : 4;
    setCvcInput(stripDigits(rawValue).slice(0, maxLen));
    setFormError(null);
    resetIdempotencyKey();
  }

  async function handleSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (isSubmitting || disabled) {
      return;
    }

    setPanTouched(true);
    setFormError(null);

    const trimmedName = cardholderName.trim();
    if (trimmedName.length === 0) {
      setFormError("Cardholder name is required.");
      return;
    }

    if (!validateLuhn(panDigits)) {
      setFormError("Card number failed Luhn check digit validation.");
      return;
    }

    const parsedExpiry = parseExpiry(expiryInput);
    if (!parsedExpiry) {
      setFormError("Enter a valid future expiration date (MM / YY).");
      return;
    }

    const expectedCvcMin = detectedBrand === "AMEX" ? 4 : 3;
    if (cvcInput.length < expectedCvcMin || cvcInput.length > 4) {
      setFormError(
        detectedBrand === "AMEX"
          ? "American Express requires a 4-digit security code."
          : "Enter a valid 3- or 4-digit security code."
      );
      return;
    }

    setIsSubmitting(true);
    const stableIdempotencyKey = idempotencyKeyRef.current;

    try {
      // PCI DSS Isolation: raw PAN & CVV travel ONLY to vault-proxy (:8081).
      const rawPanForVault = panDigits;
      const rawCvcForVault = cvcInput;

      const tokenResponse = await vaultTokenize({
        pan: rawPanForVault,
        exp_month: parsedExpiry.month,
        exp_year: parsedExpiry.year,
        cvv: rawCvcForVault,
        cardholder_name: trimmedName,
      });

      // Immediately purge raw PAN and CVC from React state.
      setPanInput("");
      setCvcInput("");

      const confirmResponse = await apiFetch<ConfirmPaymentIntentResponse>(
        `/v1/payment_intents/${encodeURIComponent(intentId)}/confirm`,
        {
          method: "POST",
          idempotencyKey: stableIdempotencyKey,
          body: {
            client_secret: clientSecret,
            token_id: tokenResponse.token_id,
            bin: tokenResponse.bin,
            last4: tokenResponse.last4,
            brand: tokenResponse.brand,
            exp_month: tokenResponse.exp_month,
            exp_year: tokenResponse.exp_year,
            customer_email: emailInput.trim() || undefined,
          },
        }
      );

      onConfirmed(confirmResponse);
    } catch (err) {
      // Also purge sensitive card fields if an error occurred post-entry.
      setCvcInput("");
      if (err instanceof ApiError) {
        setFormError(err.message);
      } else if (err instanceof Error) {
        setFormError(err.message);
      } else {
        setFormError("Unable to complete card authorization.");
      }
    } finally {
      setIsSubmitting(false);
    }
  }

  return (
    <form
      onSubmit={handleSubmit}
      className="space-y-4"
      data-testid="vault-card-form"
      noValidate
    >
      <div className="space-y-1.5">
        <Label htmlFor="checkout-cardholder">Cardholder Name</Label>
        <Input
          id="checkout-cardholder"
          data-testid="checkout-cardholder-input"
          type="text"
          autoComplete="cc-name"
          value={cardholderName}
          onChange={(e) => {
            setCardholderName(e.target.value);
            setFormError(null);
          }}
          placeholder="Name on card"
          disabled={isSubmitting || disabled}
          required
        />
      </div>

      <div className="space-y-1.5">
        <div className="flex items-center justify-between gap-2">
          <Label htmlFor="checkout-pan">Card Number</Label>
          <div className="flex items-center gap-1.5">
            {isLuhnValid && (
              <span
                className="inline-flex items-center gap-1 font-mono text-[11px] text-emerald-600 dark:text-emerald-400"
                data-testid="checkout-luhn-valid"
              >
                <CheckCircle2 className="size-3" aria-hidden="true" />
                Luhn Valid
              </span>
            )}
            <CardBrandIndicator brand={detectedBrand} />
          </div>
        </div>
        <div className="relative">
          <CreditCard
            className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
            aria-hidden="true"
          />
          <Input
            id="checkout-pan"
            data-testid="checkout-pan-input"
            type="text"
            inputMode="numeric"
            autoComplete="cc-number"
            aria-invalid={showLuhnError}
            value={panInput}
            onChange={(e) => handlePanChange(e.target.value)}
            onBlur={() => setPanTouched(true)}
            placeholder="4242 4242 4242 4242"
            disabled={isSubmitting || disabled}
            className="pl-8 font-mono tabular-nums tracking-wide"
            required
          />
        </div>
        {showLuhnError && (
          <p className="text-xs text-destructive" data-testid="checkout-luhn-error">
            Card number is incomplete or fails Luhn validation.
          </p>
        )}
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1.5">
          <Label htmlFor="checkout-expiry">Expiry (MM / YY)</Label>
          <Input
            id="checkout-expiry"
            data-testid="checkout-expiry-input"
            type="text"
            inputMode="numeric"
            autoComplete="cc-exp"
            value={expiryInput}
            onChange={(e) => handleExpiryChange(e.target.value)}
            placeholder="12 / 29"
            disabled={isSubmitting || disabled}
            className="font-mono tabular-nums"
            required
          />
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="checkout-cvc">Security Code (CVC)</Label>
          <Input
            id="checkout-cvc"
            data-testid="checkout-cvc-input"
            type="password"
            inputMode="numeric"
            autoComplete="cc-csc"
            value={cvcInput}
            onChange={(e) => handleCvcChange(e.target.value)}
            placeholder={detectedBrand === "AMEX" ? "1234" : "123"}
            disabled={isSubmitting || disabled}
            className="font-mono tabular-nums"
            required
          />
        </div>
      </div>

      <div className="space-y-1.5">
        <Label htmlFor="checkout-email">Receipt Email (optional)</Label>
        <Input
          id="checkout-email"
          data-testid="checkout-email-input"
          type="email"
          autoComplete="email"
          value={emailInput}
          onChange={(e) => setEmailInput(e.target.value)}
          placeholder="buyer@acme.test"
          disabled={isSubmitting || disabled}
        />
      </div>

      {formError && (
        <Alert variant="destructive" data-testid="checkout-form-error">
          <AlertTitle>Payment could not be processed</AlertTitle>
          <AlertDescription>{formError}</AlertDescription>
        </Alert>
      )}

      <Button
        type="submit"
        size="lg"
        className="h-11 w-full text-sm font-semibold"
        disabled={isSubmitting || disabled}
        data-testid="checkout-pay-button"
      >
        {isSubmitting ? (
          <>
            <Loader2 className="size-4 animate-spin" aria-hidden="true" />
            Tokenizing &amp; Authorizing...
          </>
        ) : (
          <>
            <Lock className="size-4" aria-hidden="true" />
            Pay{" "}
            <MoneyDisplay
              amountMinor={amountMinor}
              currency={currency}
              className="font-semibold"
            />
          </>
        )}
      </Button>

      <p className="text-center text-[11px] leading-relaxed text-muted-foreground">
        Card credentials are tokenized directly by the isolated PCI{" "}
        <code className="font-mono">vault-proxy</code>. Core API receives only an
        opaque token reference.
      </p>
    </form>
  );
}
