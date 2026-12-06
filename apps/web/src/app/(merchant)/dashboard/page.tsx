"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Clock,
  CreditCard,
  DollarSign,
  Landmark,
  RefreshCw,
  TrendingUp,
} from "lucide-react";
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
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import { OverviewCharts } from "@/components/merchant/overview-charts";
import {
  fetchPortalOverview,
  formatTimestamp,
  portalQueryKeys,
} from "@/components/merchant/portal-api";

export default function MerchantOverviewPage() {
  const router = useRouter();
  const { data, isLoading, isError, error, refetch, isFetching } = useQuery({
    queryKey: portalQueryKeys.overview,
    queryFn: fetchPortalOverview,
  });

  if (isLoading) {
    return (
      <div className="space-y-6">
        <div className="flex items-center justify-between">
          <Skeleton className="h-8 w-56" />
          <Skeleton className="h-8 w-24" />
        </div>
        <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
          {Array.from({ length: 4 }).map((_, idx) => (
            <Skeleton key={idx} className="h-32 w-full rounded-xl" />
          ))}
        </div>
        <div className="grid gap-4 lg:grid-cols-3">
          <Skeleton className="h-80 w-full rounded-xl lg:col-span-2" />
          <Skeleton className="h-80 w-full rounded-xl" />
        </div>
        <Skeleton className="h-72 w-full rounded-xl" />
      </div>
    );
  }

  if (isError || !data) {
    return (
      <Alert variant="destructive">
        <AlertTriangle className="size-4" />
        <AlertTitle>Unable to load merchant overview</AlertTitle>
        <AlertDescription className="mt-2 flex flex-wrap items-center justify-between gap-3">
          <span>
            {error instanceof Error
              ? error.message
              : "Unexpected error querying /v1/portal/overview."}
          </span>
          <Button variant="outline" size="sm" onClick={() => refetch()}>
            Retry
          </Button>
        </AlertDescription>
      </Alert>
    );
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">
            Executive Overview
          </h1>
          <p className="text-sm text-muted-foreground">
            Real-time authorization telemetry, multi-currency balances, and
            recent gateway traffic.
          </p>
        </div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => refetch()}
          disabled={isFetching}
        >
          <RefreshCw
            className={`size-3.5 ${isFetching ? "animate-spin" : ""}`}
          />
          <span>Refresh</span>
        </Button>
      </div>

      {/* 4 Institutional KPI Cards */}
      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <Card data-testid="kpi-gross-volume">
          <CardHeader className="flex flex-row items-center justify-between pb-1">
            <CardDescription className="text-xs font-medium uppercase tracking-wider">
              Gross Volume
            </CardDescription>
            <DollarSign className="size-4 text-primary" />
          </CardHeader>
          <CardContent className="space-y-1">
            <div className="text-2xl font-semibold tracking-tight">
              <MoneyDisplay
                amountMinor={data.gross_volume_minor}
                currency={data.currency}
                includeCode
              />
            </div>
            <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <CheckCircle2 className="size-3.5 text-emerald-500" />
              <span className="font-mono tabular-nums">
                {data.approved_count}
              </span>{" "}
              approved of{" "}
              <span className="font-mono tabular-nums">
                {data.total_intents}
              </span>{" "}
              intents
            </p>
          </CardContent>
        </Card>

        <Card data-testid="kpi-auth-rate">
          <CardHeader className="flex flex-row items-center justify-between pb-1">
            <CardDescription className="text-xs font-medium uppercase tracking-wider">
              Authorization Rate
            </CardDescription>
            <TrendingUp className="size-4 text-sky-500" />
          </CardHeader>
          <CardContent className="space-y-1">
            <div className="font-mono text-2xl font-semibold tabular-nums tracking-tight">
              {data.auth_rate_pct.toFixed(1)}%
            </div>
            <p className="text-xs text-muted-foreground">
              <span className="font-mono tabular-nums text-emerald-600 dark:text-emerald-400">
                {data.approved_count} approved
              </span>{" "}
              &middot;{" "}
              <span className="font-mono tabular-nums text-rose-600 dark:text-rose-400">
                {data.declined_count} declined
              </span>
            </p>
          </CardContent>
        </Card>

        <Card data-testid="kpi-net-available">
          <CardHeader className="flex flex-row items-center justify-between pb-1">
            <CardDescription className="text-xs font-medium uppercase tracking-wider">
              Net Available Balance
            </CardDescription>
            <Landmark className="size-4 text-emerald-500" />
          </CardHeader>
          <CardContent className="space-y-1">
            <div className="text-2xl font-semibold tracking-tight">
              <MoneyDisplay
                amountMinor={data.net_available_minor}
                currency={data.currency}
                includeCode
              />
            </div>
            <p className="text-xs text-muted-foreground">
              Settled payable across{" "}
              <span className="font-mono tabular-nums">
                {data.balances.length || 1}
              </span>{" "}
              {data.balances.length === 1 ? "currency" : "currencies"}
            </p>
          </CardContent>
        </Card>

        <Card data-testid="kpi-pending-auths">
          <CardHeader className="flex flex-row items-center justify-between pb-1">
            <CardDescription className="text-xs font-medium uppercase tracking-wider">
              Pending Authorizations
            </CardDescription>
            <Clock className="size-4 text-amber-500" />
          </CardHeader>
          <CardContent className="space-y-1">
            <div className="text-2xl font-semibold tracking-tight">
              <MoneyDisplay
                amountMinor={data.pending_auths_minor}
                currency={data.currency}
                includeCode
              />
            </div>
            <p className="text-xs text-muted-foreground">
              {data.pending_recon_count > 0 ? (
                <span className="font-medium text-orange-600 dark:text-orange-400">
                  {data.pending_recon_count} intent(s) pending recon
                </span>
              ) : (
                <span>Uncaptured authorized holds</span>
              )}
            </p>
          </CardContent>
        </Card>
      </div>

      {/* Interactive Trend & Decline Charts */}
      <OverviewCharts
        currency={data.currency}
        timeSeries={data.time_series}
        declineReasons={data.decline_reasons}
      />

      {/* Recent Payments Feed */}
      <Card>
        <CardHeader className="flex flex-row items-center justify-between">
          <div>
            <CardTitle>Recent Payments</CardTitle>
            <CardDescription>
              Latest payment intents — click any row to inspect PoP failover
              trace and ledger postings
            </CardDescription>
          </div>
          <Button variant="outline" size="sm" asChild>
            <Link href="/dashboard/payments">
              <span>View All</span>
              <ArrowRight className="size-3.5" />
            </Link>
          </Button>
        </CardHeader>
        <CardContent>
          {data.recent_payments.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed py-10 text-center">
              <CreditCard className="size-8 text-muted-foreground" />
              <p className="text-sm font-medium">No payment intents yet</p>
              <p className="max-w-sm text-xs text-muted-foreground">
                Use &ldquo;Create Payment Link&rdquo; in the sidebar to run a
                live test checkout with magic cards.
              </p>
            </div>
          ) : (
            <Table data-testid="recent-payments-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Amount</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead>Method</TableHead>
                  <TableHead>Capture</TableHead>
                  <TableHead>Customer / Intent</TableHead>
                  <TableHead className="text-right">Created</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {data.recent_payments.map((intent) => (
                  <TableRow
                    key={intent.id}
                    className="cursor-pointer"
                    onClick={() =>
                      router.push(`/dashboard/payments/${intent.id}`)
                    }
                  >
                    <TableCell className="font-medium">
                      <MoneyDisplay
                        amountMinor={intent.amount_minor}
                        currency={intent.currency}
                        includeCode
                      />
                    </TableCell>
                    <TableCell>
                      <PaymentStateBadge status={intent.status} />
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      {intent.card
                        ? `${intent.card.brand} •••• ${intent.card.last4}`
                        : "Awaiting card"}
                    </TableCell>
                    <TableCell>
                      <Badge variant="secondary" className="font-mono text-[11px]">
                        {intent.capture_method}
                      </Badge>
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-col">
                        <span className="max-w-52 truncate text-xs text-foreground">
                          {intent.customer_email || intent.description || "—"}
                        </span>
                        <span className="font-mono text-[11px] text-muted-foreground">
                          {intent.id.slice(0, 8)}...
                        </span>
                      </div>
                    </TableCell>
                    <TableCell className="text-right font-mono text-xs text-muted-foreground">
                      {formatTimestamp(intent.created_at)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
