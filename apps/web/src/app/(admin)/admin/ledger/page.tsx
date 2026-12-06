"use client";

import { Fragment, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  AlertTriangle,
  BookOpenCheck,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Layers,
  Play,
  RefreshCw,
  Search,
} from "lucide-react";
import { toast } from "sonner";
import { apiFetch } from "@/lib/api-client";
import type {
  AccountGroupBalance,
  LedgerJournalSummary,
  LedgerJournalWithEntries,
  TrialBalanceResponse,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { TrialBalancePill } from "@/components/admin/trial-balance-pill";
import { formatTimestamp } from "@/components/admin/admin-utils";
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
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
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

const JOURNAL_PAGE_SIZE = 25;

const EVENT_TYPE_OPTIONS = [
  "ALL",
  "AUTH_HOLD",
  "CAPTURE",
  "PARTIAL_CAPTURE",
  "VOID",
  "REFUND",
  "RECON_ADJUSTMENT",
] as const;

const ACCOUNT_TYPE_OPTIONS = [
  "ALL",
  "ASSET",
  "LIABILITY",
  "REVENUE",
  "EXPENSE",
  "EQUITY",
] as const;

function JournalEntriesInspector({ journalId }: { journalId: string }) {
  const detailQuery = useQuery({
    queryKey: ["admin", "ledger", "journal", journalId],
    queryFn: () =>
      apiFetch<LedgerJournalWithEntries>(
        `/v1/admin/ledger/journals/${journalId}`
      ),
  });

  const totalsByCurrency = useMemo(() => {
    const map = new Map<
      string,
      { debits: bigint; credits: bigint }
    >();
    for (const entry of detailQuery.data?.entries ?? []) {
      const current = map.get(entry.currency) ?? {
        debits: 0n,
        credits: 0n,
      };
      const amt = BigInt(entry.amount_minor);
      if (entry.direction === "DEBIT") {
        current.debits += amt;
      } else {
        current.credits += amt;
      }
      map.set(entry.currency, current);
    }
    return Array.from(map.entries());
  }, [detailQuery.data]);

  if (detailQuery.isLoading) {
    return (
      <div className="space-y-2 p-4">
        <Skeleton className="h-5 w-48" />
        <Skeleton className="h-16 w-full" />
      </div>
    );
  }

  if (detailQuery.isError || !detailQuery.data) {
    return (
      <div className="p-4 text-xs text-rose-400">
        Failed to load journal legs:{" "}
        {detailQuery.error instanceof Error
          ? detailQuery.error.message
          : "Unknown error"}
      </div>
    );
  }

  const { journal, entries } = detailQuery.data;

  return (
    <div
      className="space-y-3 rounded-lg border border-border/70 bg-[#090B10] p-4 text-slate-100"
      data-testid={`journal-entries-${journalId}`}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs font-mono text-slate-400">
        <div className="flex flex-wrap items-center gap-3">
          <span>
            Journal ID: <strong className="text-slate-200">{journal.id}</strong>
          </span>
          <span>
            Idempotency:{" "}
            <strong className="text-slate-200">{journal.idempotency_key}</strong>
          </span>
          {journal.reverses_journal_id && (
            <Badge
              variant="outline"
              className="border-amber-500/40 bg-amber-500/15 text-amber-300 font-mono text-[10px]"
            >
              REVERSES {journal.reverses_journal_id.slice(0, 8)}…
            </Badge>
          )}
        </div>
        {journal.payment_intent_id && (
          <span>
            Intent:{" "}
            <strong className="text-emerald-300">
              {journal.payment_intent_id}
            </strong>
          </span>
        )}
      </div>

      <Table>
        <TableHeader>
          <TableRow className="border-slate-800 hover:bg-transparent">
            <TableHead className="text-slate-400">Account Code</TableHead>
            <TableHead className="text-slate-400">Account Group</TableHead>
            <TableHead className="text-slate-400">Type</TableHead>
            <TableHead className="text-slate-400">Direction</TableHead>
            <TableHead className="text-right text-slate-400">Amount</TableHead>
            <TableHead className="text-right text-slate-400">CCY</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {entries.map((entry) => (
            <TableRow
              key={entry.id}
              className="border-slate-800/80 hover:bg-slate-900/60"
            >
              <TableCell className="font-mono text-xs text-slate-100">
                {entry.account_code}
              </TableCell>
              <TableCell className="font-mono text-xs text-slate-400">
                {entry.account_group}
              </TableCell>
              <TableCell>
                <Badge
                  variant="outline"
                  className="border-slate-700 font-mono text-[10px] text-slate-300"
                >
                  {entry.account_type}
                </Badge>
              </TableCell>
              <TableCell>
                <Badge
                  variant="outline"
                  className={cn(
                    "font-mono text-[10px]",
                    entry.direction === "DEBIT"
                      ? "border-sky-500/40 bg-sky-500/15 text-sky-300"
                      : "border-emerald-500/40 bg-emerald-500/15 text-emerald-300"
                  )}
                >
                  {entry.direction}
                </Badge>
              </TableCell>
              <TableCell className="text-right font-mono text-xs text-slate-100">
                <MoneyDisplay
                  amountMinor={entry.amount_minor}
                  currency={entry.currency}
                />
              </TableCell>
              <TableCell className="text-right font-mono text-xs text-slate-400">
                {entry.currency}
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>

      {totalsByCurrency.length > 0 && (
        <div className="flex flex-wrap items-center justify-end gap-4 border-t border-slate-800 pt-2.5 font-mono text-xs">
          {totalsByCurrency.map(([ccy, totals]) => {
            const balanced = totals.debits === totals.credits;
            return (
              <div key={ccy} className="flex items-center gap-2">
                <span className="text-slate-400">{ccy}:</span>
                <span className="text-sky-300">
                  DR <MoneyDisplay amountMinor={totals.debits} currency={ccy} />
                </span>
                <span className="text-slate-500">=</span>
                <span className="text-emerald-300">
                  CR <MoneyDisplay amountMinor={totals.credits} currency={ccy} />
                </span>
                <Badge
                  variant="outline"
                  className={cn(
                    "font-mono text-[10px]",
                    balanced
                      ? "border-emerald-500/40 bg-emerald-500/15 text-emerald-300"
                      : "border-rose-500/40 bg-rose-500/15 text-rose-300"
                  )}
                >
                  {balanced ? "ZERO-SUM OK" : "MISMATCH"}
                </Badge>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export default function AdminLedgerPage() {
  const [lastVerifiedAt, setLastVerifiedAt] = useState<string | null>(null);
  const [accountTypeFilter, setAccountTypeFilter] = useState<string>("ALL");
  const [accountGroupSearch, setAccountGroupSearch] = useState("");

  const [eventTypeFilter, setEventTypeFilter] = useState<string>("ALL");
  const [journalSearch, setJournalSearch] = useState("");
  const [journalOffset, setJournalOffset] = useState(0);
  const [expandedJournalId, setExpandedJournalId] = useState<string | null>(
    null
  );

  const trialBalanceQuery = useQuery({
    queryKey: ["admin", "ledger", "trial-balance"],
    queryFn: () =>
      apiFetch<TrialBalanceResponse>("/v1/admin/ledger/trial-balance"),
  });

  const journalsQuery = useQuery({
    queryKey: [
      "admin",
      "ledger",
      "journals",
      eventTypeFilter,
      journalOffset,
    ],
    queryFn: () => {
      const params = new URLSearchParams();
      if (eventTypeFilter !== "ALL") {
        params.set("event_type", eventTypeFilter);
      }
      params.set("limit", String(JOURNAL_PAGE_SIZE));
      params.set("offset", String(journalOffset));
      return apiFetch<LedgerJournalSummary[]>(
        `/v1/admin/ledger/journals?${params.toString()}`
      );
    },
  });

  async function handleRunLiveVerification() {
    const res = await trialBalanceQuery.refetch();
    const nowIso = new Date().toISOString();
    setLastVerifiedAt(nowIso);
    if (res.data) {
      if (res.data.is_balanced) {
        toast.success(
          `Trial Balance Verified: ${res.data.currencies.length} currencies balanced with 0 variance.`
        );
      } else {
        toast.error(
          "CRITICAL: Global Trial Balance reported non-zero variance!"
        );
      }
    } else if (res.isError) {
      toast.error("Failed to verify global trial balance.");
    }
  }

  const filteredAccountGroups = useMemo(() => {
    const groups: AccountGroupBalance[] =
      trialBalanceQuery.data?.account_groups ?? [];
    const term = accountGroupSearch.trim().toLowerCase();
    return groups.filter((g) => {
      if (
        accountTypeFilter !== "ALL" &&
        g.account_type !== accountTypeFilter
      ) {
        return false;
      }
      if (!term) return true;
      return (
        g.account_group.toLowerCase().includes(term) ||
        g.currency.toLowerCase().includes(term)
      );
    });
  }, [trialBalanceQuery.data, accountTypeFilter, accountGroupSearch]);

  const filteredJournals = useMemo(() => {
    const rows = journalsQuery.data ?? [];
    const term = journalSearch.trim().toLowerCase();
    if (!term) return rows;
    return rows.filter(
      (j) =>
        j.id.toLowerCase().includes(term) ||
        j.idempotency_key.toLowerCase().includes(term) ||
        (j.payment_intent_id?.toLowerCase().includes(term) ?? false) ||
        j.description.toLowerCase().includes(term) ||
        j.event_type.toLowerCase().includes(term)
    );
  }, [journalsQuery.data, journalSearch]);

  return (
    <div className="space-y-6" data-testid="admin-ledger-page">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            Global Double-Entry Ledger Inspector
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Verify database-enforced zero-sum invariants across every currency,
            inspect account group rollups, and audit journal legs.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          {trialBalanceQuery.data && (
            <TrialBalancePill
              isBalanced={trialBalanceQuery.data.is_balanced}
              href=""
            />
          )}
          <Button
            type="button"
            onClick={handleRunLiveVerification}
            disabled={trialBalanceQuery.isFetching}
            data-testid="run-live-verification-btn"
          >
            {trialBalanceQuery.isFetching ? (
              <RefreshCw className="size-4 animate-spin" />
            ) : (
              <Play className="size-4" />
            )}
            <span>Run Live Verification</span>
          </Button>
        </div>
      </div>

      {/* Live Trial Balance Verification Panel */}
      <Card data-testid="trial-balance-panel">
        <CardHeader className="border-b border-border/60">
          <CardTitle className="flex items-center gap-2 text-base">
            <CheckCircle2
              className={cn(
                "size-4",
                trialBalanceQuery.data?.is_balanced === false
                  ? "text-rose-400"
                  : "text-emerald-400"
              )}
            />
            Per-Currency Trial Balance Verification
          </CardTitle>
          <CardDescription>
            Asserts Σ DEBIT = Σ CREDIT (Variance = 0) across all immutable
            ledger_entries rows.
            {lastVerifiedAt && (
              <span className="ml-2 font-mono text-xs text-emerald-400">
                • Last verified {formatTimestamp(lastVerifiedAt)}
              </span>
            )}
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-4">
          {trialBalanceQuery.isLoading ? (
            <div className="space-y-2.5">
              <Skeleton className="h-10 w-full" />
              <Skeleton className="h-10 w-full" />
            </div>
          ) : trialBalanceQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Trial Balance check failed</AlertTitle>
              <AlertDescription>
                {trialBalanceQuery.error instanceof Error
                  ? trialBalanceQuery.error.message
                  : "Unable to query /v1/admin/ledger/trial-balance"}
              </AlertDescription>
            </Alert>
          ) : (trialBalanceQuery.data?.currencies.length ?? 0) === 0 ? (
            <div className="rounded-lg border border-dashed p-8 text-center text-sm text-muted-foreground">
              No ledger entries posted yet.
            </div>
          ) : (
            <Table data-testid="trial-balance-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Currency</TableHead>
                  <TableHead className="text-right">Total Debits</TableHead>
                  <TableHead className="text-right">Total Credits</TableHead>
                  <TableHead className="text-right">Net Variance</TableHead>
                  <TableHead className="text-right">Invariant Status</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {trialBalanceQuery.data?.currencies.map((row) => {
                  const ok = row.is_balanced && row.variance_minor === 0;
                  return (
                    <TableRow
                      key={row.currency}
                      data-testid={`tb-row-${row.currency}`}
                    >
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
                        <MoneyDisplay
                          amountMinor={row.variance_minor}
                          currency={row.currency}
                          colorBySign
                        />
                      </TableCell>
                      <TableCell className="text-right">
                        <Badge
                          variant="outline"
                          className={cn(
                            "font-mono text-[11px]",
                            ok
                              ? "border-emerald-500/35 bg-emerald-500/12 text-emerald-400"
                              : "border-rose-500/45 bg-rose-500/15 text-rose-400"
                          )}
                        >
                          {ok ? "BALANCED" : "UNBALANCED"}
                        </Badge>
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Account Group Rollup Summary */}
      <Card data-testid="account-group-rollup-card">
        <CardHeader className="border-b border-border/60">
          <CardTitle className="flex items-center gap-2 text-base">
            <Layers className="size-4 text-sky-400" />
            Account Group Rollup Summary
          </CardTitle>
          <CardDescription>
            Aggregated pending and posted balances across ACQ:*:RECEIVABLE,
            SYS:FEE_REVENUE, SYS:POP_COST, and MERCH:*:PAYABLE.
          </CardDescription>
          <CardAction>
            <div className="flex flex-wrap items-center gap-2">
              <Input
                value={accountGroupSearch}
                onChange={(e) => setAccountGroupSearch(e.target.value)}
                placeholder="Filter account group..."
                className="h-8 w-44 font-mono text-xs"
                aria-label="Filter account groups"
              />
              <Select
                value={accountTypeFilter}
                onValueChange={setAccountTypeFilter}
              >
                <SelectTrigger className="h-8 w-36 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {ACCOUNT_TYPE_OPTIONS.map((t) => (
                    <SelectItem key={t} value={t}>
                      {t === "ALL" ? "All Types" : t}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </CardAction>
        </CardHeader>
        <CardContent className="pt-4">
          {trialBalanceQuery.isLoading ? (
            <Skeleton className="h-32 w-full" />
          ) : filteredAccountGroups.length === 0 ? (
            <div className="rounded-lg border border-dashed p-6 text-center text-sm text-muted-foreground">
              No account groups match the selected filter.
            </div>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>Account Group</TableHead>
                  <TableHead>Type</TableHead>
                  <TableHead>Currency</TableHead>
                  <TableHead className="text-right">Pending</TableHead>
                  <TableHead className="text-right">Posted</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {filteredAccountGroups.map((grp) => (
                  <TableRow key={`${grp.account_group}:${grp.currency}`}>
                    <TableCell className="font-mono text-xs font-medium">
                      {grp.account_group}
                    </TableCell>
                    <TableCell>
                      <Badge
                        variant="outline"
                        className="font-mono text-[10px]"
                      >
                        {grp.account_type}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      {grp.currency}
                    </TableCell>
                    <TableCell className="text-right">
                      <MoneyDisplay
                        amountMinor={grp.pending_minor}
                        currency={grp.currency}
                      />
                    </TableCell>
                    <TableCell className="text-right">
                      <MoneyDisplay
                        amountMinor={grp.posted_minor}
                        currency={grp.currency}
                        colorBySign
                      />
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Searchable Journal & Entry Explorer */}
      <Card data-testid="journal-explorer-card">
        <CardHeader className="border-b border-border/60">
          <CardTitle className="flex items-center gap-2 text-base">
            <BookOpenCheck className="size-4 text-emerald-400" />
            Journal &amp; Entry Explorer
          </CardTitle>
          <CardDescription>
            Click any journal row to inspect every balanced DEBIT and CREDIT leg.
          </CardDescription>
          <CardAction>
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative">
                <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                <Input
                  value={journalSearch}
                  onChange={(e) => setJournalSearch(e.target.value)}
                  placeholder="Search ID, intent, idempotency..."
                  className="h-8 w-56 pl-8 font-mono text-xs"
                  aria-label="Search ledger journals"
                />
              </div>
              <Select
                value={eventTypeFilter}
                onValueChange={(v) => {
                  setEventTypeFilter(v);
                  setJournalOffset(0);
                  setExpandedJournalId(null);
                }}
              >
                <SelectTrigger className="h-8 w-44 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {EVENT_TYPE_OPTIONS.map((ev) => (
                    <SelectItem key={ev} value={ev}>
                      {ev === "ALL" ? "All Event Types" : ev}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </CardAction>
        </CardHeader>
        <CardContent className="pt-4">
          {journalsQuery.isLoading ? (
            <div className="space-y-2.5">
              {Array.from({ length: 5 }).map((_, i) => (
                <Skeleton key={i} className="h-11 w-full" />
              ))}
            </div>
          ) : journalsQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Failed to load ledger journals</AlertTitle>
              <AlertDescription>
                {journalsQuery.error instanceof Error
                  ? journalsQuery.error.message
                  : "Unable to query /v1/admin/ledger/journals"}
              </AlertDescription>
            </Alert>
          ) : filteredJournals.length === 0 ? (
            <div className="rounded-lg border border-dashed p-8 text-center text-sm text-muted-foreground">
              No ledger journals match your current filters.
            </div>
          ) : (
            <>
              <Table data-testid="journals-table">
                <TableHeader>
                  <TableRow>
                    <TableHead className="w-8" />
                    <TableHead>Event Type</TableHead>
                    <TableHead>Status</TableHead>
                    <TableHead>Description</TableHead>
                    <TableHead>Payment Intent</TableHead>
                    <TableHead>Created</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {filteredJournals.map((journal) => {
                    const isExpanded = expandedJournalId === journal.id;
                    return (
                      <Fragment key={journal.id}>
                        <TableRow
                          className="cursor-pointer"
                          onClick={() =>
                            setExpandedJournalId(
                              isExpanded ? null : journal.id
                            )
                          }
                          aria-expanded={isExpanded}
                          data-testid={`journal-row-${journal.id}`}
                        >
                          <TableCell>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon-xs"
                              aria-label={
                                isExpanded
                                  ? "Collapse journal entries"
                                  : "Expand journal entries"
                              }
                            >
                              {isExpanded ? (
                                <ChevronDown className="size-4" />
                              ) : (
                                <ChevronRight className="size-4" />
                              )}
                            </Button>
                          </TableCell>
                          <TableCell>
                            <Badge
                              variant="secondary"
                              className="font-mono text-[11px]"
                            >
                              {journal.event_type}
                            </Badge>
                          </TableCell>
                          <TableCell>
                            <Badge
                              variant="outline"
                              className="font-mono text-[11px]"
                            >
                              {journal.status}
                            </Badge>
                          </TableCell>
                          <TableCell className="max-w-xs truncate text-xs">
                            {journal.description}
                          </TableCell>
                          <TableCell className="font-mono text-xs text-muted-foreground">
                            {journal.payment_intent_id
                              ? `${journal.payment_intent_id.slice(0, 8)}…`
                              : "—"}
                          </TableCell>
                          <TableCell className="font-mono text-xs text-muted-foreground">
                            {formatTimestamp(journal.created_at)}
                          </TableCell>
                        </TableRow>
                        {isExpanded && (
                          <TableRow className="hover:bg-transparent">
                            <TableCell colSpan={6} className="p-2">
                              <JournalEntriesInspector journalId={journal.id} />
                            </TableCell>
                          </TableRow>
                        )}
                      </Fragment>
                    );
                  })}
                </TableBody>
              </Table>

              <div className="mt-4 flex items-center justify-between border-t border-border/50 pt-3">
                <span className="font-mono text-xs text-muted-foreground">
                  Showing {filteredJournals.length} journals (offset{" "}
                  {journalOffset})
                </span>
                <div className="flex items-center gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={journalOffset === 0}
                    onClick={() =>
                      setJournalOffset((prev) =>
                        Math.max(0, prev - JOURNAL_PAGE_SIZE)
                      )
                    }
                  >
                    Previous
                  </Button>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={
                      (journalsQuery.data?.length ?? 0) < JOURNAL_PAGE_SIZE
                    }
                    onClick={() =>
                      setJournalOffset((prev) => prev + JOURNAL_PAGE_SIZE)
                    }
                  >
                    Next
                  </Button>
                </div>
              </div>
            </>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
