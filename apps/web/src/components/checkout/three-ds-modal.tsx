"use client";

import { useRef, useState } from "react";
import { Loader2, ShieldCheck } from "lucide-react";
import { ApiError, apiFetch, generateIdempotencyKey } from "@/lib/api-client";
import type {
  ConfirmPaymentIntentResponse,
  SupportedCurrency,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

export interface ThreeDsModalProps {
  open: boolean;
  intentId: string;
  clientSecret: string;
  merchantName: string;
  amountMinor: number;
  currency: SupportedCurrency;
  onCompleted: (response: ConfirmPaymentIntentResponse) => void;
}

export function ThreeDsModal({
  open,
  intentId,
  clientSecret,
  merchantName,
  amountMinor,
  currency,
  onCompleted,
}: ThreeDsModalProps) {
  const [otp, setOtp] = useState("");
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const idempotencyKeyRef = useRef<string>(generateIdempotencyKey());

  async function handleChallengeSubmit(
    event: React.FormEvent<HTMLFormElement>
  ) {
    event.preventDefault();
    if (isSubmitting) {
      return;
    }

    const trimmedOtp = otp.trim();
    if (trimmedOtp.length === 0) {
      setErrorMessage("Enter the 6-digit 3DS2 one-time verification code.");
      return;
    }

    setErrorMessage(null);
    setIsSubmitting(true);
    try {
      const response = await apiFetch<ConfirmPaymentIntentResponse>(
        `/v1/payment_intents/${encodeURIComponent(intentId)}/confirm`,
        {
          method: "POST",
          idempotencyKey: idempotencyKeyRef.current,
          body: {
            client_secret: clientSecret,
            three_ds_otp: trimmedOtp,
          },
        }
      );
      onCompleted(response);
    } catch (err) {
      if (err instanceof ApiError) {
        setErrorMessage(err.message);
      } else if (err instanceof Error) {
        setErrorMessage(err.message);
      } else {
        setErrorMessage("3DS2 authentication failed.");
      }
    } finally {
      setIsSubmitting(false);
    }
  }

  return (
    <Dialog open={open}>
      <DialogContent
        showCloseButton={false}
        className="sm:max-w-md"
        data-testid="threeds-modal"
      >
        <DialogHeader>
          <div className="flex items-center justify-between gap-2">
            <Badge
              variant="outline"
              className="gap-1.5 border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400"
            >
              <ShieldCheck className="size-3.5" aria-hidden="true" />
              3D Secure 2.2 ACS
            </Badge>
            <span className="font-mono text-xs text-muted-foreground">
              Sandbox ACS
            </span>
          </div>
          <DialogTitle className="pt-2">
            Additional Bank Verification Required
          </DialogTitle>
          <DialogDescription>
            Confirm your payment of{" "}
            <MoneyDisplay
              amountMinor={amountMinor}
              currency={currency}
              includeCode
              className="font-semibold text-foreground"
            />{" "}
            to <span className="font-medium text-foreground">{merchantName}</span>.
          </DialogDescription>
        </DialogHeader>

        <div className="rounded-lg border border-border bg-muted/40 p-3 text-xs text-muted-foreground">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span>
              Sandbox hint: OTP{" "}
              <code className="font-mono font-semibold text-foreground">
                123456
              </code>{" "}
              approves; any other code declines.
            </span>
            <Button
              type="button"
              variant="outline"
              size="xs"
              data-testid="threeds-fill-otp"
              onClick={() => {
                setOtp("123456");
                setErrorMessage(null);
                idempotencyKeyRef.current = generateIdempotencyKey();
              }}
            >
              Use 123456
            </Button>
          </div>
        </div>

        <form onSubmit={handleChallengeSubmit} className="space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="threeds-otp">One-Time Passcode</Label>
            <Input
              id="threeds-otp"
              data-testid="threeds-otp-input"
              type="text"
              inputMode="numeric"
              autoComplete="one-time-code"
              value={otp}
              onChange={(e) => {
                setOtp(e.target.value.replace(/\D/g, "").slice(0, 6));
                setErrorMessage(null);
                idempotencyKeyRef.current = generateIdempotencyKey();
              }}
              placeholder="123456"
              className="text-center font-mono text-lg tracking-[0.3em] tabular-nums"
              disabled={isSubmitting}
              required
            />
          </div>

          {errorMessage && (
            <Alert variant="destructive">
              <AlertDescription>{errorMessage}</AlertDescription>
            </Alert>
          )}

          <Button
            type="submit"
            size="lg"
            className="w-full"
            disabled={isSubmitting}
            data-testid="threeds-submit"
          >
            {isSubmitting ? (
              <>
                <Loader2 className="size-4 animate-spin" aria-hidden="true" />
                Verifying with ACS...
              </>
            ) : (
              "Complete 3DS2 Authentication"
            )}
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}
