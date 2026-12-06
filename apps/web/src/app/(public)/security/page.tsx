import Link from "next/link";
import {
  FileCheck2,
  Fingerprint,
  KeyRound,
  Lock,
  Scale,
  ShieldCheck,
  ShieldOff,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";

export default function SecurityTrustCenterPage() {
  return (
    <div className="mx-auto max-w-7xl space-y-10 px-4 py-10 sm:px-6 lg:px-8 lg:py-12">
      <div className="max-w-3xl space-y-3">
        <Badge
          variant="outline"
          className="gap-1.5 border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400"
        >
          <ShieldCheck className="size-3.5" aria-hidden="true" />
          PCI DSS v4.0.1 Zero-PAN Trust Center
        </Badge>
        <h1 className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
          Isolated Cardholder Data Boundary &amp; Ledger Cryptography
        </h1>
        <p className="text-sm leading-relaxed text-muted-foreground sm:text-base">
          AegisPay separates cardholder data handling from the core ledger and
          orchestration platform. Raw PAN and CVV never touch Core API memory,
          PostgreSQL tables, Next.js server actions, or structured logs.
        </p>
      </div>

      {/* Zero-PAN Boundary Flow */}
      <Card className="border-primary/25 bg-card">
        <CardHeader>
          <CardTitle>Zero-PAN Network Boundary</CardTitle>
          <CardDescription>
            How Hosted Checkout (<code className="font-mono">/pay/[intentId]</code>)
            keeps Core API and PostgreSQL completely out of raw PAN/CVV scope.
          </CardDescription>
        </CardHeader>
        <CardContent className="grid grid-cols-1 gap-4 md:grid-cols-3">
          <div className="rounded-xl border border-border bg-background p-4 space-y-2">
            <span className="font-mono text-xs font-semibold text-primary">
              1. CLIENT BROWSER
            </span>
            <h3 className="text-sm font-semibold text-foreground">
              Direct Vault Tokenization
            </h3>
            <p className="text-xs leading-relaxed text-muted-foreground">
              <code className="font-mono">VaultCardForm</code> posts PAN &amp; CVV
              exclusively to <code className="font-mono">vault-proxy:8081</code>{" "}
              and wipes sensitive fields from React state immediately on response.
            </p>
          </div>

          <div className="rounded-xl border border-border bg-background p-4 space-y-2">
            <span className="font-mono text-xs font-semibold text-primary">
              2. VAULT PROXY
            </span>
            <h3 className="text-sm font-semibold text-foreground">
              AES-256-GCM + Ephemeral CVV
            </h3>
            <p className="text-xs leading-relaxed text-muted-foreground">
              Encrypts PAN with authenticated AES-256-GCM, computes keyed
              HMAC-SHA256 fingerprint, holds CVV in volatile memory with strict
              TTL zeroization, and returns <code className="font-mono">tok_...</code>.
            </p>
          </div>

          <div className="rounded-xl border border-border bg-background p-4 space-y-2">
            <span className="font-mono text-xs font-semibold text-primary">
              3. CORE GATEWAY &amp; LEDGER
            </span>
            <h3 className="text-sm font-semibold text-foreground">
              Opaque Token Processing Only
            </h3>
            <p className="text-xs leading-relaxed text-muted-foreground">
              Core API receives only <code className="font-mono">token_id</code>,
              BIN, last-4, expiry, and card brand. Detokenization happens solely
              via allowlisted SSRF-protected proxy forwarding to upstream PoPs.
            </p>
          </div>
        </CardContent>
      </Card>

      {/* Control Grid */}
      <div className="grid grid-cols-1 gap-5 md:grid-cols-2 lg:grid-cols-3">
        <Card>
          <CardHeader className="space-y-2">
            <Lock className="size-5 text-primary" aria-hidden="true" />
            <CardTitle className="text-base">
              AES-256-GCM &amp; Keyed Fingerprints
            </CardTitle>
          </CardHeader>
          <CardContent className="text-xs leading-relaxed text-muted-foreground">
            Vault tokens seal PAN payloads with 96-bit unique nonces under
            AES-256-GCM. Card deduplication uses keyed HMAC-SHA256 digests so
            plaintext card numbers are never indexed or searchable.
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="space-y-2">
            <ShieldOff className="size-5 text-primary" aria-hidden="true" />
            <CardTitle className="text-base">
              Ephemeral CVV Zeroization
            </CardTitle>
          </CardHeader>
          <CardContent className="text-xs leading-relaxed text-muted-foreground">
            In compliance with PCI DSS storage restrictions on Sensitive
            Authentication Data (SAD), CVV buffers use Rust{" "}
            <code className="font-mono">Zeroizing</code> wrappers and expire
            from RAM automatically after authorization.
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="space-y-2">
            <FileCheck2 className="size-5 text-primary" aria-hidden="true" />
            <CardTitle className="text-base">
              PCI DSS Req 6.4.3 &amp; 11.6.1 CSP
            </CardTitle>
          </CardHeader>
          <CardContent className="text-xs leading-relaxed text-muted-foreground">
            <code className="font-mono">/pay/[intentId]</code> enforces{" "}
            <code className="font-mono">script-src &apos;self&apos;</code>,{" "}
            <code className="font-mono">object-src &apos;none&apos;</code>,{" "}
            <code className="font-mono">frame-ancestors &apos;none&apos;</code>, and
            an audited first-party manifest in{" "}
            <code className="font-mono">security/checkout-script-inventory.json</code>.
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="space-y-2">
            <Scale className="size-5 text-primary" aria-hidden="true" />
            <CardTitle className="text-base">
              Immutable Double-Entry Ledger
            </CardTitle>
          </CardHeader>
          <CardContent className="text-xs leading-relaxed text-muted-foreground">
            Posted <code className="font-mono">ledger_entries</code> are strictly
            append-only. Database triggers block mutations and enforce exact
            zero-sum balance per currency; corrections occur exclusively via
            compensating reversal journals.
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="space-y-2">
            <KeyRound className="size-5 text-primary" aria-hidden="true" />
            <CardTitle className="text-base">
              Argon2id &amp; SHA-256 Auth Hygiene
            </CardTitle>
          </CardHeader>
          <CardContent className="text-xs leading-relaxed text-muted-foreground">
            Portal passwords are salted and hashed with Argon2id, sessions live
            in <code className="font-mono">HttpOnly; SameSite=Lax</code> cookies,
            and M2M API keys (<code className="font-mono">sk_test_...</code>) are
            stored exclusively as SHA-256 digests with prefix lookup.
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="space-y-2">
            <Fingerprint className="size-5 text-primary" aria-hidden="true" />
            <CardTitle className="text-base">
              HMAC-SHA256 Signed Webhooks
            </CardTitle>
          </CardHeader>
          <CardContent className="text-xs leading-relaxed text-muted-foreground">
            All outgoing webhook events include timestamped{" "}
            <code className="font-mono">X-Aegis-Signature</code> headers and
            support replay-window enforcement plus 1-click manual outbox replay
            from the Merchant Portal.
          </CardContent>
        </Card>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-border bg-card p-6">
        <div className="space-y-1">
          <h2 className="text-base font-semibold text-foreground">
            Verify the Zero-PAN Flow Yourself
          </h2>
          <p className="text-xs text-muted-foreground">
            Launch a sandbox checkout and inspect your browser network tab: raw
            PAN is sent only to <code className="font-mono">:8081</code>, never{" "}
            <code className="font-mono">:8080</code>.
          </p>
        </div>
        <div className="flex gap-3">
          <Button asChild>
            <Link href="/sandbox">Launch Sandbox Checkout</Link>
          </Button>
          <Button asChild variant="outline">
            <Link href="/docs">Read API Docs</Link>
          </Button>
        </div>
      </div>
    </div>
  );
}
