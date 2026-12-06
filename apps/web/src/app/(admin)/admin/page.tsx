"use client";

import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import {
  Activity,
  AlertTriangle,
  ArrowUpRight,
  Building2,
  CheckCircle2,
  DollarSign,
  Network,
  RefreshCw,
  Scale,
  TrendingUp,
} from "lucide-react";
import { apiFetch } from "@/lib/api-client";
import type { AdminOverviewResponse } from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { TrialBalancePill } from "@/components/admin/trial-balance-pill";
import {
  formatTimestamp,
  getCircuitStateStyle,
} from "@/components/admin/admin-utils";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { cn } from "@/lib/utils";

export default function AdminCommandCenterPage() {
  const overviewQuery = useQuery({
    queryKey: ["admin", "overview"],
    queryFn: () => apiFetch<AdminOverviewResponse>("/v1/admin/overview"),
    refetchInterval: 20_000,
  });

  if (overviewQuery.isLoading) {
    return (
      <div className="space-y-6" data-testid="admin-overview-loading">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="space-y-2">
            <Skeleton className="h-7 w-64" />
            <Skeleton className="h-4 w-88" />
          </div>
          <Skeleton className="h-8 w-56 rounded-full" />
        </div>
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-5">
          {Array.from({ length: 5 }).map((_, i) => (
            <Skeleton key={i} className="h-28 rounded-xl" />
          ))}
        </div>
        <div className="grid gap-4 lg:grid-cols-2">
          <Skeleton className="h-64 rounded-xl" />
          <Skeleton className="h-64 rounded-xl" />
        </div>
      </div>
    );
  }

  if (overviewQuery.isError || !overviewQuery.data) {
    return (
      <Alert variant="destructive" data-testid="admin-overview-error">
        <AlertTriangle className="size-4" />
        <AlertTitle>Failed to load Command Center telemetry</AlertTitle>
        <AlertDescription className="flex flex-wrap items-center justify-between gap-3">
          <span>
            {overviewQuery.error instanceof Error
              ? overviewQuery.error.message
              : "Unexpected error querying /v1/admin/overview"}
          </span>
          <Button
            variant="outline"
            size="sm"
            onClick={() => overviewQuery.refetch()}
          >
            <RefreshCw className="size-3.5" />
            Retry
          </Button>
        </AlertDescription>
      </Alert>
    );
  }

  const data = overviewQuery.data;

  return (
    <div className="space-y-6" data-testid="admin-command-center">
      {/* Header + Trial Balance Status Pill */}
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            Platform Command Center
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Global platform GMV, PoP circuit-breaker health, double-entry
            solvency, and reconciliation alerts.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <TrialBalancePill isBalanced={data.trial_balance_balanced} />
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => overviewQuery.refetch()}
            disabled={overviewQuery.isFetching}
            aria-label="Refresh platform telemetry"
          >
            <RefreshCw
              className={cn(
                "size-3.5",
                overviewQuery.isFetching && "animate-spin"
              )}
            />
            <span>Refresh</span>
          </Button>
        </div>
      </div>

      {/* 5 Platform KPI Cards */}
      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-5">
        <Card data-testid="kpi-global-gmv">
          <CardHeader className="pb-2">
            <CardDescription className="flex items-center justify-between text-xs uppercase tracking-wider">
              <span>Global GMV</span>
              <DollarSign className="size-3.5 text-emerald-400" />
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold">
              <MoneyDisplay amountMinor={data.global_gmv_minor} currency="USD" />
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              Authorized &amp; captured aggregate
            </p>
          </CardContent>
        </Card>

        <Card data-testid="kpi-auth-rate">
          <CardHeader className="pb-2">
            <CardDescription className="flex items-center justify-between text-xs uppercase tracking-wider">
              <span>Global Auth Rate</span>
              <Activity className="size-3.5 text-sky-400" />
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="font-mono text-2xl font-semibold tabular-nums">
              {data.auth_rate_pct.toFixed(1)}%
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              Across all active PoP routes
            </p>
          </CardContent>
        </Card>

        <Card data-testid="kpi-net-margin">
          <CardHeader className="pb-2">
            <CardDescription className="flex items-center justify-between text-xs uppercase tracking-wider">
              <span>Gateway Net Margin</span>
              <TrendingUp className="size-3.5 text-emerald-400" />
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-semibold">
              <MoneyDisplay
                amountMinor={data.net_margin_minor}
                currency="USD"
                colorBySign
                showSign
              />
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              SYS:FEE_REVENUE − SYS:POP_COST
            </p>
          </CardContent>
        </Card>

        <Card data-testid="kpi-active-merchants">
          <CardHeader className="pb-2">
            <CardDescription className="flex items-center justify-between text-xs uppercase tracking-wider">
              <span>Active Merchants</span>
              <Building2 className="size-3.5 text-indigo-400" />
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="flex items-baseline justify-between">
              <span className="font-mono text-2xl font-semibold tabular-nums">
                {data.active_merchants}
              </span>
              <Link
                href="/admin/merchants"
                className="inline-flex items-center gap-1 text-xs text-primary hover:underline"
              >
                Directory <ArrowUpRight className="size-3" />
              </Link>
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              Live processing tenants
            </p>
          </CardContent>
        </Card>

        <Card
          data-testid="kpi-open-recon"
          className={cn(
            data.open_recon_count > 0 && "border-orange-500/40 bg-orange-500/5"
          )}
        >
          <CardHeader className="pb-2">
            <CardDescription className="flex items-center justify-between text-xs uppercase tracking-wider">
              <span>Open Recon Alerts</span>
              <Scale
                className={cn(
                  "size-3.5",
                  data.open_recon_count > 0
                    ? "text-orange-400"
                    : "text-emerald-400"
                )}
              />
            </CardDescription>
          </CardHeader>
          <CardContent>
            <div className="flex items-baseline justify-between">
              <span
                className={cn(
                  "font-mono text-2xl font-semibold tabular-nums",
                  data.open_recon_count > 0 && "text-orange-400"
                )}
              >
                {data.open_recon_count}
              </span>
              <Link
                href="/admin/recon"
                className="inline-flex items-center gap-1 text-xs text-primary hover:underline"
              >
                Workbench <ArrowUpRight className="size-3" />
              </Link>
            </div>
            <p className="mt-1 text-xs text-muted-foreground">
              UNKNOWN_PENDING_RECON intents
            </p>
          </CardContent>
        </Card>
      </div>

      {/* PoP Connector Health Summary + Per-Currency Trial Balance */}
      <div className="grid gap-6 lg:grid-cols-12">
        {/* PoP Connector Health Cards */}
        <Card className="lg:col-span-7" data-testid="overview-connectors-card">
          <CardHeader className="border-b border-border/60">
            <CardTitle className="flex items-center gap-2 text-base">
              <Network className="size-4 text-emerald-400" />
              PoP Connector Health
            </CardTitle>
            <CardDescription>
              Live Valkey circuit-breaker telemetry &amp; failover priority
              order
            </CardDescription>
            <CardAction>
              <Button variant="outline" size="sm" asChild>
                <Link href="/admin/connectors">
                  Manage Routing <ArrowUpRight className="size-3.5" />
                </Link>
              </Button>
            </CardAction>
          </CardHeader>
          <CardContent className="pt-4">
            {data.connectors.length === 0 ? (
              <div className="rounded-lg border border-dashed p-6 text-center text-sm text-muted-foreground">
                No PoP connectors configured.
              </div>
            ) : (
              <div className="grid gap-3 sm:grid-cols-2">
                {data.connectors
                  .slice()
                  .sort((a, b) => a.priority - b.priority)
                  .map((connector) => {
                    const cbStyle = getCircuitStateStyle(connector.circuit_state);
                    return (
                      <div
                        key={connector.id}
                        className={cn(
                          "rounded-xl border bg-muted/25 p-3.5 transition-colors",
                          connector.circuit_state === "OPEN" &&
                            "border-rose-500/40 bg-rose-500/5",
                          !connector.enabled && "opacity-70"
                        )}
                      >
                        <div className="flex items-start justify-between gap-2">
                          <div>
                            <div className="flex items-center gap-2">
                              <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] font-semibold">
                                #{connector.priority}
                              </span>
                              <span className="font-medium text-sm">
                                {connector.display_name}
                              </span>
                            </div>
                            <div className="mt-0.5 font-mono text-xs text-muted-foreground">
                              {connector.provider_id}
                            </div>
                          </div>
                          <Badge
                            variant="outline"
                            className={cn(
                              "gap-1.5 font-mono text-[10px]",
                              cbStyle.badgeClass
                            )}
                          >
                            <span
                              className={cn(
                                "size-1.5 rounded-full",
                                cbStyle.dotClass,
                                cbStyle.pulse && "animate-pulse"
                              )}
                            />
                            {cbStyle.label}
                          </Badge>
                        </div>

                        <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-2.5 text-xs">
                          <span className="font-mono text-muted-foreground">
                            {connector.cost_bps} bps +{" "}
                            <MoneyDisplay
                              amountMinor={connector.cost_fixed_minor}
                              currency="USD"
                            />
                          </span>
                          <div className="flex items-center gap-2">
                            <span className="font-mono text-[11px] text-muted-foreground">
                              Failures: {connector.consecutive_failures}
                            </span>
                            <Badge
                              variant={connector.enabled ? "secondary" : "outline"}
                              className="font-mono text-[10px]"
                            >
                              {connector.enabled ? "ENABLED" : "DISABLED"}
                            </Badge>
                          </div>
                        </div>

                        {connector.last_error && (
                          <div className="mt-2 truncate rounded bg-rose-500/10 px-2 py-1 font-mono text-[11px] text-rose-400">
                            {connector.last_error}
                          </div>
                        )}
                      </div>
                    );
                  })}
              </div>
            )}
          </CardContent>
        </Card>

        {/* Global Trial Balance Snapshot */}
        <Card className="lg:col-span-5" data-testid="overview-trial-balance-card">
          <CardHeader className="border-b border-border/60">
            <CardTitle className="flex items-center gap-2 text-base">
              <CheckCircle2
                className={cn(
                  "size-4",
                  data.trial_balance_balanced
                    ? "text-emerald-400"
                    : "text-rose-400"
                )}
              />
              Per-Currency Trial Balance
            </CardTitle>
            <CardDescription>
              Real-time PostgreSQL double-entry zero-sum verification
            </CardDescription>
            <CardAction>
              <Button variant="outline" size="sm" asChild>
                <Link href="/admin/ledger">
                  Ledger Inspector <ArrowUpRight className="size-3.5" />
                </Link>
              </Button>
            </CardAction>
          </CardHeader>
          <CardContent className="pt-4">
            {data.trial_balance.length === 0 ? (
              <div className="rounded-lg border border-dashed p-6 text-center text-sm text-muted-foreground">
                No posted ledger entries recorded yet.
              </div>
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>CCY</TableHead>
                    <TableHead className="text-right">Debits</TableHead>
                    <TableHead className="text-right">Credits</TableHead>
                    <TableHead className="text-right">Variance</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {data.trial_balance.map((row) => (
                    <TableRow key={row.currency}>
                      <TableCell className="font-mono font-semibold">
                        {row.currency}
                      </TableCell>
                      <TableCell className="text-right">
                        <MoneyDisplay
                          amountMinor={row.total_debits_minor}
                          currency={row.currency}
                        />
                      </TableCell>
                      <TableCell className="text-right">
                        <MoneyDisplay
                          amountMinor={row.total_credits_minor}
                          currency={row.currency}
                        />
                      </TableCell>
                      <TableCell className="text-right">
                        <Badge
                          variant="outline"
                          className={cn(
                            "font-mono text-[11px]",
                            row.is_balanced && row.variance_minor === 0
                              ? "border-emerald-500/30 bg-emerald-500/12 text-emerald-400"
                              : "border-rose-500/40 bg-rose-500/15 text-rose-400"
                          )}
                        >
                          <MoneyDisplay
                            amountMinor={row.variance_minor}
                            currency={row.currency}
                          />
                        </Badge>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )}
            <div className="mt-4 flex items-center justify-between border-t border-border/50 pt-3 text-xs text-muted-foreground">
              <span>Open Circuit Breakers</span>
              <span className="font-mono font-semibold text-foreground">
                {data.open_circuit_breakers}
              </span>
            </div>
            {data.connectors[0] && (
              <div className="mt-1 flex items-center justify-between text-xs text-muted-foreground">
                <span>Last Connector Sync</span>
                <span className="font-mono">
                  {formatTimestamp(data.connectors[0].updated_at)}
                </span>
              </div>
            )}
          </CardContent>
        </Card>
      </div>
    </div>
  );
}
