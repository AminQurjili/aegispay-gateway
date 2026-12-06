import Link from "next/link";
import {
  ArrowRight,
  BookOpen,
  Building2,
  GitFork,
  Layers,
  Lock,
  Scale,
  ShieldCheck,
  Terminal,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { LivePipelineVisualizer } from "@/components/public/live-pipeline-visualizer";

interface TelemetryStat {
  value: string;
  label: string;
  detail: string;
}

const TELEMETRY_STATS: readonly TelemetryStat[] = [
  {
    value: "0.00",
    label: "Trial Balance Variance",
    detail: "Deferred PostgreSQL zero-sum trigger on every journal",
  },
  {
    value: "<12s",
    label: "PoP Timeout Bound",
    detail: "Ambiguous responses transition safely to UNKNOWN_PENDING_RECON",
  },
  {
    value: "Zero-PAN",
    label: "Core DB Scope",
    detail: "Raw PAN/CVV isolated inside AES-256-GCM vault-proxy",
  },
  {
    value: "4-Phase",
    label: "Strangler Fig",
    detail: "Evolves seamlessly from PoP gateway to direct ISO 8583 acquirer",
  },
] as const;

export default function LandingPage() {
  return (
    <div className="relative overflow-hidden">
      {/* Subtle radial emerald grid background */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-x-0 top-0 -z-10 h-[620px] bg-[radial-gradient(ellipse_80%_60%_at_50%_-10%,oklch(0.68_0.165_162_/_0.14),transparent)]"
      />
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-x-0 top-0 -z-10 h-[560px] bg-[linear-gradient(to_right,oklch(0.5_0.02_255_/_0.06)_1px,transparent_1px),linear-gradient(to_bottom,oklch(0.5_0.02_255_/_0.06)_1px,transparent_1px)] bg-[size:48px_48px] [mask-image:radial-gradient(ellipse_75%_65%_at_50%_20%,#000_40%,transparent_100%)]"
      />

      {/* Editorial Hero */}
      <section className="mx-auto max-w-7xl px-4 pt-14 pb-16 sm:px-6 lg:px-8 lg:pt-20 lg:pb-20">
        <div className="grid grid-cols-1 items-center gap-10 lg:grid-cols-12 lg:gap-12">
          <div className="space-y-6 lg:col-span-6">
            <Badge
              variant="outline"
              className="gap-1.5 border-primary/30 bg-primary/10 px-3 py-1 text-xs font-medium text-primary"
            >
              <ShieldCheck className="size-3.5" aria-hidden="true" />
              V1 Production Gateway • PCI DSS v4.0.1 Isolated
            </Badge>

            <h1 className="text-4xl font-bold tracking-tight text-foreground sm:text-5xl lg:text-[3.25rem] lg:leading-[1.08]">
              Global Payment Infrastructure Built for{" "}
              <span className="text-primary">Deterministic Scale</span>
            </h1>

            <p className="max-w-xl text-base leading-relaxed text-muted-foreground sm:text-lg">
              AegisPay pairs a Rust typestate payment state machine, cascading
              multi-PoP routing, and PostgreSQL-enforced double-entry accounting
              with an isolated zero-PAN tokenization vault.
            </p>

            <div className="flex flex-wrap items-center gap-3 pt-1">
              <Button asChild size="lg" className="h-11 px-5 text-sm font-semibold">
                <Link href="/sandbox" data-testid="hero-sandbox-cta">
                  Launch Live Sandbox Checkout
                  <ArrowRight className="size-4" aria-hidden="true" />
                </Link>
              </Button>
              <Button
                asChild
                variant="outline"
                size="lg"
                className="h-11 px-4 text-sm font-medium"
              >
                <Link href="/docs" data-testid="hero-docs-cta">
                  <BookOpen className="size-4" aria-hidden="true" />
                  API Docs
                </Link>
              </Button>
            </div>

            <div className="flex flex-wrap items-center gap-2 pt-2 text-xs text-muted-foreground">
              <span>Jump straight to an operations console:</span>
              <Link
                href="/dashboard"
                className="inline-flex items-center gap-1 rounded-md border border-border bg-card px-2.5 py-1 font-medium text-foreground transition-colors hover:bg-muted"
              >
                <Building2 className="size-3.5 text-primary" aria-hidden="true" />
                Merchant Portal
              </Link>
              <Link
                href="/admin"
                className="inline-flex items-center gap-1 rounded-md border border-border bg-card px-2.5 py-1 font-medium text-foreground transition-colors hover:bg-muted"
              >
                <Terminal className="size-3.5 text-primary" aria-hidden="true" />
                Back Office
              </Link>
            </div>
          </div>

          <div className="lg:col-span-6">
            <LivePipelineVisualizer />
          </div>
        </div>
      </section>

      {/* Telemetry Strip */}
      <section className="border-y border-border/80 bg-card/60">
        <div className="mx-auto grid max-w-7xl grid-cols-1 divide-y divide-border/70 sm:grid-cols-2 sm:divide-x sm:divide-y-0 lg:grid-cols-4">
          {TELEMETRY_STATS.map((stat) => (
            <div key={stat.label} className="space-y-1.5 px-6 py-6">
              <p className="font-mono text-2xl font-bold tracking-tight text-primary tabular-nums sm:text-3xl">
                {stat.value}
              </p>
              <p className="text-sm font-semibold text-foreground">{stat.label}</p>
              <p className="text-xs leading-relaxed text-muted-foreground">
                {stat.detail}
              </p>
            </div>
          ))}
        </div>
      </section>

      {/* 4-Pillar Bento Grid */}
      <section className="mx-auto max-w-7xl px-4 py-16 sm:px-6 lg:px-8 lg:py-20">
        <div className="max-w-2xl space-y-2">
          <p className="font-mono text-xs font-semibold uppercase tracking-widest text-primary">
            Core Architecture Invariants
          </p>
          <h2 className="text-2xl font-bold tracking-tight text-foreground sm:text-3xl">
            Engineered so financial corruption cannot compile or commit
          </h2>
          <p className="text-sm text-muted-foreground sm:text-base">
            Every payment flow enforces strict invariants from browser input to
            settlement statement.
          </p>
        </div>

        <div className="mt-8 grid grid-cols-1 gap-5 md:grid-cols-2">
          <Card className="border-border/80 bg-card/80">
            <CardHeader className="space-y-2">
              <div className="flex size-10 items-center justify-center rounded-lg border border-primary/25 bg-primary/10 text-primary">
                <Layers className="size-5" aria-hidden="true" />
              </div>
              <CardTitle className="text-lg">Typestate Payment FSM</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3 text-sm text-muted-foreground">
              <p>
                Compile-time Rust typestates govern every transition across{" "}
                <code className="font-mono text-xs text-foreground">CREATED</code>,{" "}
                <code className="font-mono text-xs text-foreground">AUTHORIZING</code>,{" "}
                <code className="font-mono text-xs text-foreground">REQUIRES_ACTION</code>,{" "}
                <code className="font-mono text-xs text-foreground">AUTHORIZED</code>, and{" "}
                <code className="font-mono text-xs text-foreground">CAPTURED</code>.
              </p>
              <p className="font-mono text-xs text-emerald-700 dark:text-emerald-400">
                Timeout ambiguity → UNKNOWN_PENDING_RECON (never silent Failed)
              </p>
            </CardContent>
          </Card>

          <Card className="border-border/80 bg-card/80">
            <CardHeader className="space-y-2">
              <div className="flex size-10 items-center justify-center rounded-lg border border-primary/25 bg-primary/10 text-primary">
                <Scale className="size-5" aria-hidden="true" />
              </div>
              <CardTitle className="text-lg">Double-Entry Ledger</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3 text-sm text-muted-foreground">
              <p>
                All monetary math uses <code className="font-mono text-xs text-foreground">i64</code>{" "}
                integer minor units exclusively. Every journal commits atomically
                with intent state and transactional outbox events using deterministic
                account lock ordering.
              </p>
              <p className="font-mono text-xs text-emerald-700 dark:text-emerald-400">
                Append-only entries • Deferred DB trigger enforces ΣDEBIT = ΣCREDIT
              </p>
            </CardContent>
          </Card>

          <Card className="border-border/80 bg-card/80">
            <CardHeader className="space-y-2">
              <div className="flex size-10 items-center justify-center rounded-lg border border-primary/25 bg-primary/10 text-primary">
                <GitFork className="size-5" aria-hidden="true" />
              </div>
              <CardTitle className="text-lg">Cascading PoP Failover</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3 text-sm text-muted-foreground">
              <p>
                Priority rule routing evaluates currency capability and Valkey
                circuit breakers. Retryable soft declines on{" "}
                <code className="font-mono text-xs text-foreground">pop_sim_primary</code>{" "}
                cascade instantaneously to{" "}
                <code className="font-mono text-xs text-foreground">pop_sim_backup</code>.
              </p>
              <p className="font-mono text-xs text-emerald-700 dark:text-emerald-400">
                Zero open DB transactions during external PoP HTTP I/O
              </p>
            </CardContent>
          </Card>

          <Card className="border-border/80 bg-card/80">
            <CardHeader className="space-y-2">
              <div className="flex size-10 items-center justify-center rounded-lg border border-primary/25 bg-primary/10 text-primary">
                <Lock className="size-5" aria-hidden="true" />
              </div>
              <CardTitle className="text-lg">PCI DSS v4.0.1 Isolation</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3 text-sm text-muted-foreground">
              <p>
                Raw card PAN and CVV post directly from browser to the isolated{" "}
                <code className="font-mono text-xs text-foreground">vault-proxy</code>{" "}
                boundary. Core API, PostgreSQL, and logs receive only opaque{" "}
                <code className="font-mono text-xs text-foreground">tok_...</code> tokens.
              </p>
              <p className="font-mono text-xs text-emerald-700 dark:text-emerald-400">
                Strict CSP script-src &apos;self&apos; + Req 6.4.3 script inventory
              </p>
            </CardContent>
          </Card>
        </div>

        {/* Bottom CTA band */}
        <div className="mt-12 flex flex-col items-start justify-between gap-6 rounded-2xl border border-primary/25 bg-accent/35 p-6 sm:flex-row sm:items-center sm:p-8">
          <div className="space-y-1.5">
            <h3 className="text-lg font-semibold text-foreground">
              Test every payment outcome in 30 seconds
            </h3>
            <p className="text-sm text-muted-foreground">
              Mint a real sandbox PaymentIntent, open Hosted Checkout, and test
              instant capture, failover, 3DS2 challenge, and timeout recovery.
            </p>
          </div>
          <div className="flex flex-wrap gap-3">
            <Button asChild size="lg">
              <Link href="/sandbox">Open Sandbox Playground</Link>
            </Button>
            <Button asChild variant="outline" size="lg">
              <Link href="/status">View Live Status</Link>
            </Button>
          </div>
        </div>
      </section>
    </div>
  );
}
