"use client";

import { Suspense, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import {
  Building2,
  KeyRound,
  Loader2,
  Lock,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import { ApiError } from "@/lib/api-client";
import { getDefaultRouteForRole, loginWithCredentials } from "@/lib/auth";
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

function sanitizeRedirectTarget(rawNext: string | null): string | null {
  if (!rawNext) {
    return null;
  }
  if (!rawNext.startsWith("/") || rawNext.startsWith("//")) {
    return null;
  }
  return rawNext;
}

function LoginFormContent() {
  const router = useRouter();
  const searchParams = useSearchParams();
  const nextParam = sanitizeRedirectTarget(searchParams.get("next"));

  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  async function handleSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setErrorMessage(null);
    setIsSubmitting(true);

    try {
      const response = await loginWithCredentials({
        email: email.trim(),
        password,
      });
      const defaultRoute = getDefaultRouteForRole(response.role);
      const destination = nextParam ?? defaultRoute;
      router.push(destination);
      router.refresh();
    } catch (err) {
      if (err instanceof ApiError) {
        setErrorMessage(err.message);
      } else if (err instanceof Error) {
        setErrorMessage(err.message);
      } else {
        setErrorMessage("Authentication failed. Check your credentials.");
      }
    } finally {
      setIsSubmitting(false);
    }
  }

  function fillLocalMerchant() {
    setEmail("merchant@acme.local");
    setPassword("MerchantDev!2026");
    setErrorMessage(null);
  }

  function fillLocalAdmin() {
    setEmail("admin@aegispay.local");
    setPassword("AdminDev!2026");
    setErrorMessage(null);
  }

  return (
    <div className="mx-auto flex max-w-6xl items-center px-4 py-12 sm:px-6 lg:px-8 lg:py-16">
      <div className="grid w-full grid-cols-1 overflow-hidden rounded-2xl border border-border bg-card shadow-sm lg:grid-cols-12">
        {/* Left Institutional Context Pane */}
        <div className="flex flex-col justify-between gap-8 border-b border-border bg-muted/40 p-8 lg:col-span-5 lg:border-r lg:border-b-0">
          <div className="space-y-4">
            <Badge
              variant="outline"
              className="gap-1.5 border-primary/30 bg-primary/10 text-primary"
            >
              <ShieldCheck className="size-3.5" aria-hidden="true" />
              Argon2id + HttpOnly Session
            </Badge>
            <h1 className="text-2xl font-bold tracking-tight text-foreground sm:text-3xl">
              Sign in to AegisPay Operations
            </h1>
            <p className="text-sm leading-relaxed text-muted-foreground">
              Unified role-aware authentication routes merchant teams to the{" "}
              <span className="font-medium text-foreground">Merchant Portal</span>{" "}
              and operations personnel to the{" "}
              <span className="font-medium text-foreground">Back Office</span>.
            </p>
          </div>

          <div className="space-y-3 rounded-xl border border-border/80 bg-background/80 p-4 text-xs">
            <div className="flex items-center gap-2 font-medium text-foreground">
              <Lock className="size-4 text-primary" aria-hidden="true" />
              Session Security Controls
            </div>
            <ul className="space-y-1.5 text-muted-foreground">
              <li>• Passwords verified with Argon2id</li>
              <li>• Short-lived JWT stored in HttpOnly SameSite=Lax cookie</li>
              <li>• Zero session secrets persisted in localStorage</li>
            </ul>
          </div>
        </div>

        {/* Right Sign-In Form */}
        <div className="p-6 sm:p-8 lg:col-span-7">
          <Card className="border-0 bg-transparent py-0 ring-0">
            <CardHeader className="px-0 pt-0">
              <CardTitle className="text-xl">Account Credentials</CardTitle>
              <CardDescription>
                Enter your workspace email and password to continue.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-6 px-0 pb-0">
              <form onSubmit={handleSubmit} className="space-y-4">
                <div className="space-y-1.5">
                  <Label htmlFor="login-email">Work Email</Label>
                  <Input
                    id="login-email"
                    data-testid="login-email"
                    type="email"
                    autoComplete="email"
                    value={email}
                    onChange={(e) => setEmail(e.target.value)}
                    placeholder="merchant@acme.local"
                    required
                  />
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="login-password">Password</Label>
                  <Input
                    id="login-password"
                    data-testid="login-password"
                    type="password"
                    autoComplete="current-password"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    placeholder="••••••••••••"
                    required
                  />
                </div>

                {errorMessage && (
                  <Alert variant="destructive" data-testid="login-error-alert">
                    <AlertTitle>Sign-in rejected</AlertTitle>
                    <AlertDescription>{errorMessage}</AlertDescription>
                  </Alert>
                )}

                <Button
                  type="submit"
                  size="lg"
                  className="w-full"
                  disabled={isSubmitting}
                  data-testid="login-submit"
                >
                  {isSubmitting ? (
                    <>
                      <Loader2 className="size-4 animate-spin" aria-hidden="true" />
                      Verifying Session...
                    </>
                  ) : (
                    <>
                      <KeyRound className="size-4" aria-hidden="true" />
                      Sign In
                    </>
                  )}
                </Button>
              </form>

              {/* Clearly labeled Local Dev Credentials quick-fill */}
              <div className="rounded-xl border border-dashed border-border bg-muted/30 p-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-mono text-xs font-semibold uppercase tracking-wider text-muted-foreground">
                    Local Dev Credentials
                  </span>
                  <span className="text-[11px] text-muted-foreground">
                    Seeded sandbox accounts
                  </span>
                </div>

                <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="h-auto justify-start gap-2.5 px-3 py-2 text-left"
                    onClick={fillLocalMerchant}
                    data-testid="quickfill-merchant"
                  >
                    <Building2
                      className="size-4 shrink-0 text-primary"
                      aria-hidden="true"
                    />
                    <span className="flex flex-col leading-tight">
                      <span className="text-xs font-semibold text-foreground">
                        Merchant Demo
                      </span>
                      <span className="font-mono text-[10px] text-muted-foreground">
                        merchant@acme.local
                      </span>
                    </span>
                  </Button>

                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="h-auto justify-start gap-2.5 px-3 py-2 text-left"
                    onClick={fillLocalAdmin}
                    data-testid="quickfill-admin"
                  >
                    <ShieldAlert
                      className="size-4 shrink-0 text-amber-500"
                      aria-hidden="true"
                    />
                    <span className="flex flex-col leading-tight">
                      <span className="text-xs font-semibold text-foreground">
                        Ops Admin
                      </span>
                      <span className="font-mono text-[10px] text-muted-foreground">
                        admin@aegispay.local
                      </span>
                    </span>
                  </Button>
                </div>
              </div>

              <p className="text-center text-xs text-muted-foreground">
                Just exploring?{" "}
                <Link href="/sandbox" className="font-medium text-primary hover:underline">
                  Create a public sandbox checkout
                </Link>{" "}
                without signing in.
              </p>
            </CardContent>
          </Card>
        </div>
      </div>
    </div>
  );
}

export default function LoginPage() {
  return (
    <Suspense
      fallback={
        <div className="mx-auto max-w-6xl px-4 py-16 text-center text-sm text-muted-foreground">
          Loading sign-in workspace...
        </div>
      }
    >
      <LoginFormContent />
    </Suspense>
  );
}
