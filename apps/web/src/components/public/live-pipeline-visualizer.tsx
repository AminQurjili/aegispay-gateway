"use client";

import { useEffect, useState } from "react";
import {
  CheckCircle2,
  GitBranch,
  KeyRound,
  Pause,
  Play,
  Scale,
  ShieldAlert,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

interface PipelineStage {
  id: string;
  step: string;
  title: string;
  service: string;
  latency: string;
  summary: string;
  codeBlock: string;
}

const PIPELINE_STAGES: readonly PipelineStage[] = [
  {
    id: "tokenize",
    step: "01",
    title: "Tokenize",
    service: "vault-proxy:8081",
    latency: "4ms",
    summary:
      "Browser posts PAN/CVV directly to isolated vault-proxy. AES-256-GCM seals PAN, zeroizes CVV TTL, and returns opaque tok_...",
    codeBlock: `POST /vault/v1/tokens
→ 201 Created
{
  "token_id": "tok_01JFK7Z8M2A9Q",
  "bin": "424242",
  "last4": "4242",
  "brand": "VISA",
  "fingerprint": "hmac_sha256:9f3a...c210"
}`,
  },
  {
    id: "route",
    step: "02",
    title: "Route",
    service: "routing-engine",
    latency: "2ms",
    summary:
      "Deterministic rule router checks currency support & Valkey circuit breakers, ranking pop_sim_primary ahead of pop_sim_backup.",
    codeBlock: `routing::select_route(USD, merchant_id)
├─ primary:  pop_sim_primary  [CIRCUIT: CLOSED]
├─ fallback: pop_sim_backup   [CIRCUIT: CLOSED]
└─ timeout_budget: 12000ms (strict bound)`,
  },
  {
    id: "authorize",
    step: "03",
    title: "Authorize",
    service: "pop-connector",
    latency: "38ms",
    summary:
      "Typestate FSM transitions Created → Authorizing. Soft declines cascade to backup; timeouts enter UNKNOWN_PENDING_RECON.",
    codeBlock: `Attempt #1 → pop_sim_primary
  status: CAPTURED | auth_code: "APPR01"
  pop_reference: "sim_auth_94b1e7"
  fsm_state: PaymentIntent<Captured>`,
  },
  {
    id: "ledger",
    step: "04",
    title: "Double-Entry Ledger",
    service: "ledger::post_journal",
    latency: "6ms",
    summary:
      "Single atomic PostgreSQL transaction updates intent, posts balanced DEBIT=CREDIT entries in i64 minor units, and queues Outbox webhook.",
    codeBlock: `TX BEGIN (deterministic account lock order)
  DEBIT   ACQ:SIM:RECEIVABLE:USD     4200
  CREDIT  MERCH:DEMO:PAYABLE:USD     4050
  CREDIT  REV:GATEWAY:FEES:USD        150
ASSERT SUM(DEBIT) - SUM(CREDIT) == 0 ✓`,
  },
] as const;

export function LivePipelineVisualizer() {
  const [activeIndex, setActiveIndex] = useState(0);
  const [autoPlay, setAutoPlay] = useState(true);

  useEffect(() => {
    if (!autoPlay) {
      return;
    }
    const timer = window.setInterval(() => {
      setActiveIndex((prev) => (prev + 1) % PIPELINE_STAGES.length);
    }, 3200);
    return () => window.clearInterval(timer);
  }, [autoPlay]);

  const currentStage = PIPELINE_STAGES[activeIndex] ?? PIPELINE_STAGES[0];

  if (!currentStage) {
    return null;
  }

  return (
    <div
      className="relative overflow-hidden rounded-2xl border border-border bg-card/90 p-5 shadow-sm backdrop-blur-md"
      data-testid="live-pipeline-visualizer"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/80 pb-3.5">
        <div className="flex items-center gap-2">
          <span className="relative flex size-2.5">
            <span className="absolute inline-flex size-full animate-ping rounded-full bg-emerald-500 opacity-75" />
            <span className="relative inline-flex size-2.5 rounded-full bg-emerald-500" />
          </span>
          <span className="font-mono text-xs font-medium uppercase tracking-wider text-foreground">
            Live Execution Pipeline
          </span>
        </div>

        <div className="flex items-center gap-2">
          <Badge
            variant="outline"
            className="border-emerald-500/30 bg-emerald-500/10 font-mono text-[11px] text-emerald-700 dark:text-emerald-400"
          >
            Zero-PAN Verified
          </Badge>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={autoPlay ? "Pause pipeline animation" : "Play pipeline animation"}
            onClick={() => setAutoPlay((prev) => !prev)}
          >
            {autoPlay ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
          </Button>
        </div>
      </div>

      <div
        className="mt-4 grid grid-cols-2 gap-2 sm:grid-cols-4"
        role="tablist"
        aria-label="Payment pipeline stages"
      >
        {PIPELINE_STAGES.map((stage, index) => {
          const isActive = index === activeIndex;
          return (
            <button
              key={stage.id}
              type="button"
              role="tab"
              aria-selected={isActive}
              onClick={() => {
                setActiveIndex(index);
                setAutoPlay(false);
              }}
              className={cn(
                "group flex flex-col items-start gap-1 rounded-lg border p-2.5 text-left transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                isActive
                  ? "border-primary/50 bg-accent/70 text-foreground shadow-xs"
                  : "border-border/70 bg-muted/40 text-muted-foreground hover:border-border hover:bg-muted/80 hover:text-foreground"
              )}
            >
              <div className="flex w-full items-center justify-between gap-1">
                <span className="font-mono text-[11px] font-semibold text-primary">
                  {stage.step}
                </span>
                <span className="font-mono text-[10px] tabular-nums text-muted-foreground">
                  {stage.latency}
                </span>
              </div>
              <span className="text-xs font-semibold leading-tight">
                {stage.title}
              </span>
            </button>
          );
        })}
      </div>

      <div className="mt-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-xs font-medium text-foreground">
            {currentStage.id === "tokenize" && (
              <KeyRound className="size-4 text-primary" aria-hidden="true" />
            )}
            {currentStage.id === "route" && (
              <GitBranch className="size-4 text-primary" aria-hidden="true" />
            )}
            {currentStage.id === "authorize" && (
              <ShieldAlert className="size-4 text-primary" aria-hidden="true" />
            )}
            {currentStage.id === "ledger" && (
              <Scale className="size-4 text-primary" aria-hidden="true" />
            )}
            <span>{currentStage.service}</span>
          </div>
          <span className="inline-flex items-center gap-1 font-mono text-[11px] text-emerald-700 dark:text-emerald-400">
            <CheckCircle2 className="size-3.5" aria-hidden="true" />
            Deterministic Step
          </span>
        </div>

        <p className="text-xs leading-relaxed text-muted-foreground">
          {currentStage.summary}
        </p>

        <pre className="overflow-x-auto rounded-lg border border-border/80 bg-zinc-950 p-3.5 font-mono text-[11px] leading-relaxed text-zinc-100 tabular-nums">
          <code>{currentStage.codeBlock}</code>
        </pre>
      </div>
    </div>
  );
}
