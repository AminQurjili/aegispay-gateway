"use client";

import { useState } from "react";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import {
  AlertTriangle,
  ChevronLeft,
  ChevronRight,
  Download,
  Landmark,
  Loader2,
  RefreshCw,
} from "lucide-react";
import { toast } from "sonner";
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
import {
  downloadPortalLedgerCsv,
  fetchPortalBalances,
  fetchPortalLedgerEntries,
  formatTimestamp,
  portalQueryKeys,
} from "@/components/merchant/portal-api";

const PAGE_SIZE = 50;

export default function MerchantBalancesPage() {
  const [offset, setOffset] = useState(0);
  const [exportingCsv, setExportingCsv] = useState(false);

  const balancesQuery = useQuery({
    queryKey: portalQueryKeys.balances,
    queryFn: fetchPortalBalances,
  });

  const ledgerQuery = useQuery({
    queryKey: portalQueryKeys.ledger({ limit: PAGE_SIZE, offset }),
    queryFn: () => fetchPortalLedgerEntries(PAGE_SIZE, offset),
  });

  async function handleExportCsv() {
    setExportingCsv(true);
    try {
      await downloadPortalLedgerCsv();
      toast.success("Ledger statement CSV exported");
    } catch (err) {
      toast.error(
        err instanceof Error ? err.message : "Failed to export ledger CSV"
      );
    } finally {
      setExportingCsv(false);
    }
  }

  function handleRefreshAll() {
    void balancesQuery.refetch();
    void ledgerQuery.refetch();
  }

  const balances = balancesQuery.data ?? [];
  const entries = ledgerQuery.data ?? [];

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">
            Balances &amp; Ledger Statements
          </h1>
          <p className="text-sm text-muted-foreground">
            Multi-currency pending holds, settled payable balances, and
            immutable double-entry ledger history.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={handleRefreshAll}
            disabled={balancesQuery.isFetching || ledgerQuery.isFetching}
          >
            <RefreshCw
              className={`size-3.5 ${
                balancesQuery.isFetching || ledgerQuery.isFetching
                  ? "animate-spin"
                  : ""
              }`}
            />
            <span>Refresh</span>
          </Button>
          <Button
            type="button"
            size="sm"
            onClick={handleExportCsv}
            disabled={exportingCsv}
            data-testid="export-csv-btn"
          >
            {exportingCsv ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <Download className="size-3.5" />
            )}
            <span>Export CSV</span>
          </Button>
        </div>
      </div>

      {/* Multi-Currency Balance Cards */}
      {balancesQuery.isLoading ? (
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {Array.from({ length: 3 }).map((_, idx) => (
            <Skeleton key={idx} className="h-36 w-full rounded-xl" />
          ))}
        </div>
      ) : balancesQuery.isError ? (
        <Alert variant="destructive">
          <AlertTriangle className="size-4" />
          <AlertTitle>Unable to load balances</AlertTitle>
          <AlertDescription>
            {balancesQuery.error instanceof Error
              ? balancesQuery.error.message
              : "Failed to fetch /v1/portal/balances."}
          </AlertDescription>
        </Alert>
      ) : balances.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center justify-center gap-2 py-10 text-center">
            <Landmark className="size-8 text-muted-foreground" />
            <p className="text-sm font-medium">No active currency balances</p>
            <p className="text-xs text-muted-foreground">
              Currency accounts initialize automatically upon your first
              authorized or captured transaction.
            </p>
          </CardContent>
        </Card>
      ) : (
        <div
          className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3"
          data-testid="currency-balances-grid"
        >
          {balances.map((bal) => (
            <Card key={bal.currency} data-testid={`balance-card-${bal.currency}`}>
              <CardHeader className="flex flex-row items-center justify-between pb-2">
                <div>
                  <CardTitle className="font-mono text-base">
                    {bal.currency}
                  </CardTitle>
                  <CardDescription className="text-xs">
                    Merchant Payable Account
                  </CardDescription>
                </div>
                <Badge variant="outline" className="font-mono text-xs">
                  {bal.currency}
                </Badge>
              </CardHeader>
              <CardContent className="space-y-3">
                <div>
                  <p className="text-xs text-muted-foreground">
                    Posted / Available Balance
                  </p>
                  <p className="mt-0.5 text-2xl font-semibold tracking-tight">
                    <MoneyDisplay
                      amountMinor={bal.available_minor}
                      currency={bal.currency}
                      includeCode
                    />
                  </p>
                </div>
                <div className="flex items-center justify-between border-t pt-2.5 text-xs">
                  <span className="text-muted-foreground">
                    Pending Holds (Auth)
                  </span>
                  <MoneyDisplay
                    amountMinor={bal.pending_minor}
                    currency={bal.currency}
                    includeCode
                    className="font-medium text-amber-700 dark:text-amber-400"
                  />
                </div>
              </CardContent>
            </Card>
          ))}
        </div>
      )}

      {/* Double-Entry Ledger Statement Table */}
      <Card>
        <CardHeader>
          <CardTitle>Double-Entry Ledger Statement</CardTitle>
          <CardDescription>
            Every authorization hold, capture, fee deduction, and refund posting
            in minor-unit precision
          </CardDescription>
        </CardHeader>
        <CardContent>
          {ledgerQuery.isLoading ? (
            <div className="space-y-2">
              {Array.from({ length: 6 }).map((_, idx) => (
                <Skeleton key={idx} className="h-11 w-full" />
              ))}
            </div>
          ) : ledgerQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Unable to load ledger entries</AlertTitle>
              <AlertDescription>
                {ledgerQuery.error instanceof Error
                  ? ledgerQuery.error.message
                  : "Failed to query /v1/portal/ledger/entries."}
              </AlertDescription>
            </Alert>
          ) : entries.length === 0 ? (
            <div className="rounded-lg border border-dashed py-12 text-center text-sm text-muted-foreground">
              No ledger entries recorded yet.
            </div>
          ) : (
            <Table data-testid="ledger-statement-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Timestamp</TableHead>
                  <TableHead>Event Type</TableHead>
                  <TableHead>Account Code</TableHead>
                  <TableHead>Direction</TableHead>
                  <TableHead>Amount</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead>Payment Intent</TableHead>
                  <TableHead>Description</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {entries.map((entry) => (
                  <TableRow key={entry.entry_id}>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {formatTimestamp(entry.created_at)}
                    </TableCell>
                    <TableCell>
                      <Badge variant="secondary" className="font-mono text-xs">
                        {entry.event_type}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      {entry.account_code}
                    </TableCell>
                    <TableCell>
                      <Badge
                        variant="outline"
                        className={
                          entry.direction === "CREDIT"
                            ? "border-emerald-500/30 bg-emerald-500/10 font-mono text-xs text-emerald-700 dark:text-emerald-400"
                            : "border-sky-500/30 bg-sky-500/10 font-mono text-xs text-sky-700 dark:text-sky-400"
                        }
                      >
                        {entry.direction}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-medium">
                      <MoneyDisplay
                        amountMinor={entry.amount_minor}
                        currency={entry.currency}
                        includeCode
                      />
                    </TableCell>
                    <TableCell>
                      <Badge variant="outline" className="font-mono text-[11px]">
                        {entry.journal_status}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      {entry.payment_intent_id ? (
                        <Link
                          href={`/dashboard/payments/${entry.payment_intent_id}`}
                          className="text-primary underline-offset-4 hover:underline"
                        >
                          {entry.payment_intent_id.slice(0, 8)}...
                        </Link>
                      ) : (
                        <span className="text-muted-foreground">—</span>
                      )}
                    </TableCell>
                    <TableCell className="max-w-56 truncate text-xs text-muted-foreground">
                      {entry.description}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}

          {/* Pagination */}
          <div className="mt-4 flex items-center justify-between border-t pt-4 text-xs text-muted-foreground">
            <span className="font-mono tabular-nums">
              Showing {entries.length === 0 ? 0 : offset + 1}&ndash;
              {offset + entries.length}
            </span>
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() =>
                  setOffset((prev) => Math.max(0, prev - PAGE_SIZE))
                }
                disabled={offset === 0 || ledgerQuery.isFetching}
              >
                <ChevronLeft className="size-3.5" />
                <span>Previous</span>
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => setOffset((prev) => prev + PAGE_SIZE)}
                disabled={entries.length < PAGE_SIZE || ledgerQuery.isFetching}
              >
                <span>Next</span>
                <ChevronRight className="size-3.5" />
              </Button>
            </div>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
