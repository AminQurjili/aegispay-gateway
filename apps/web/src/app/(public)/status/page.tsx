"use client";

import { useQuery } from "@tanstack/react-query";
import { Activity, CheckCircle2, AlertTriangle, XCircle, RefreshCw } from "lucide-react";
import { apiFetch } from "@/lib/api-client";
import type { ServiceHealthItem, SystemStatusResponse } from "@/lib/types";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { cn } from "@/lib/utils";

const SERVICE_DISPLAY_META: Record<
  string,
  { title: string; role: string }
> = {
  api: {
    title: "Gateway Core API",
    role: "Axum HTTP server, typestate payment orchestrator & OpenAPI",
  },
  postgres: {
    title: "PostgreSQL Ledger",
    role: "Double-entry ledger, transactional outbox & idempotency store",
  },
  valkey: {
    title: "Valkey Cache & Breakers",
    role: "Sliding-window rate limiter & PoP circuit-breaker state",
  },
  vault_proxy: {
    title: "Vault Proxy (PCI Boundary)",
    role: "AES-256-GCM PAN encryption, HMAC fingerprint & detokenizing proxy",
  },
  pop_sim_primary: {
    title: "PoP Simulator Primary",
    role: "Priority 1 upstream acquirer connector (pop_sim_primary)",
  },
  pop_sim_backup: {
    title: "PoP Simulator Backup",
    role: "Priority 2 cascading failover acquirer (pop_sim_backup)",
  },
};

function getStatusPillStyle(status: ServiceHealthItem["status"]): {
  label: string;
  badgeClass: string;
  dotClass: string;
} {
  switch (status) {
    case "healthy":
      return {
        label: "Operational",
        badgeClass:
          "border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400",
        dotClass: "bg-emerald-500",
      };
    case "degraded":
      return {
        label: "Degraded",
        badgeClass:
          "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400",
        dotClass: "bg-amber-500",
      };
    case "down":
      return {
        label: "Unavailable",
        badgeClass:
          "border-rose-500/30 bg-rose-500/12 text-rose-700 dark:text-rose-400",
        dotClass: "bg-rose-500",
      };
  }
}

export default function StatusPage() {
  const { data, isLoading, isError, error, refetch, isFetching } = useQuery({
    queryKey: ["public", "status"],
    queryFn: () => apiFetch<SystemStatusResponse>("/v1/public/status"),
    refetchInterval: 5_000,
    retry: 1,
  });

  const overallStyle = data ? getStatusPillStyle(data.overall_status) : null;

  return (
    <div className="mx-auto max-w-7xl space-y-8 px-4 py-10 sm:px-6 lg:px-8 lg:py-12">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-end sm:justify-between">
        <div className="space-y-2">
          <Badge
            variant="outline"
            className="gap-1.5 border-primary/30 bg-primary/10 text-primary"
          >
            <Activity className="size-3.5" aria-hidden="true" />
            Live Infrastructure Telemetry
          </Badge>
          <h1 className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
            System Status &amp; PoP Health
          </h1>
          <p className="text-sm text-muted-foreground sm:text-base">
            Polls <code className="font-mono">/v1/public/status</code> every 5
            seconds across Core API, Ledger DB, Valkey, Vault Proxy, and upstream
            PoPs.
          </p>
        </div>

        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => {
            void refetch();
          }}
          disabled={isFetching}
          data-testid="status-refresh-button"
        >
          <RefreshCw
            className={cn("size-3.5", isFetching && "animate-spin")}
            aria-hidden="true"
          />
          Refresh Now
        </Button>
      </div>

      {/* Overall Health Banner */}
      {data && overallStyle && (
        <div
          className="flex flex-col justify-between gap-4 rounded-xl border border-border bg-card p-5 sm:flex-row sm:items-center"
          data-testid="status-overall-banner"
        >
          <div className="flex items-center gap-3">
            {data.overall_status === "healthy" && (
              <CheckCircle2
                className="size-6 shrink-0 text-emerald-500"
                aria-hidden="true"
              />
            )}
            {data.overall_status === "degraded" && (
              <AlertTriangle
                className="size-6 shrink-0 text-amber-500"
                aria-hidden="true"
              />
            )}
            {data.overall_status === "down" && (
              <XCircle
                className="size-6 shrink-0 text-rose-500"
                aria-hidden="true"
              />
            )}
            <div>
              <div className="flex items-center gap-2">
                <h2 className="text-lg font-semibold text-foreground">
                  {data.overall_status === "healthy"
                    ? "All Core & PoP Systems Operational"
                    : data.overall_status === "degraded"
                      ? "Partial Degradation Detected"
                      : "Service Disruption Detected"}
                </h2>
                <Badge
                  variant="outline"
                  className={cn("font-mono text-xs", overallStyle.badgeClass)}
                  data-testid="status-overall-pill"
                >
                  {overallStyle.label}
                </Badge>
              </div>
              <p className="mt-0.5 font-mono text-xs text-muted-foreground tabular-nums">
                Last checked: {new Date(data.checked_at).toLocaleTimeString()}
              </p>
            </div>
          </div>

          <span className="font-mono text-xs text-muted-foreground tabular-nums">
            {data.services.length} components monitored
          </span>
        </div>
      )}

      {isLoading && (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {Array.from({ length: 6 }).map((_, i) => (
            <Card key={i} className="animate-pulse">
              <CardHeader>
                <div className="h-5 w-40 rounded bg-muted" />
              </CardHeader>
              <CardContent>
                <div className="h-4 w-full rounded bg-muted" />
              </CardContent>
            </Card>
          ))}
        </div>
      )}

      {isError && (
        <Alert variant="destructive" data-testid="status-error-alert">
          <AlertTitle>Status endpoint unreachable</AlertTitle>
          <AlertDescription>
            {error instanceof Error
              ? error.message
              : "Unable to query /v1/public/status."}
          </AlertDescription>
        </Alert>
      )}

      {data && (
        <div
          className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3"
          data-testid="status-components-grid"
        >
          {data.services.map((service) => {
            const style = getStatusPillStyle(service.status);
            const meta = SERVICE_DISPLAY_META[service.name] ?? {
              title: service.name,
              role: "AegisPay infrastructure component",
            };

            return (
              <Card
                key={service.name}
                data-testid={`status-card-${service.name}`}
              >
                <CardHeader className="pb-2">
                  <div className="flex items-start justify-between gap-2">
                    <div className="space-y-0.5">
                      <CardTitle className="text-base">{meta.title}</CardTitle>
                      <p className="font-mono text-[11px] text-muted-foreground">
                        {service.name}
                      </p>
                    </div>
                    <Badge
                      variant="outline"
                      className={cn("gap-1.5 text-xs", style.badgeClass)}
                    >
                      <span
                        className={cn("size-1.5 rounded-full", style.dotClass)}
                        aria-hidden="true"
                      />
                      {style.label}
                    </Badge>
                  </div>
                </CardHeader>
                <CardContent className="space-y-3">
                  <p className="text-xs leading-relaxed text-muted-foreground">
                    {meta.role}
                  </p>

                  <div className="flex items-center justify-between border-t border-border/70 pt-2.5 text-xs">
                    <span className="text-muted-foreground">Probe Latency</span>
                    <span className="font-mono font-semibold text-foreground tabular-nums">
                      {service.latency_ms !== null
                        ? `${service.latency_ms} ms`
                        : "—"}
                    </span>
                  </div>

                  {service.detail && (
                    <p className="rounded-md border border-amber-500/25 bg-amber-500/10 px-2.5 py-1.5 font-mono text-[11px] text-amber-700 dark:text-amber-300">
                      {service.detail}
                    </p>
                  )}
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}
    </div>
  );
}
