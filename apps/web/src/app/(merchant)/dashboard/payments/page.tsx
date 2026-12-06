"use client";

import { useMemo, useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  flexRender,
  getCoreRowModel,
  useReactTable,
  type ColumnDef,
} from "@tanstack/react-table";
import {
  AlertTriangle,
  ArrowRight,
  ChevronLeft,
  ChevronRight,
  CreditCard,
  FilterX,
  RefreshCw,
  Search,
} from "lucide-react";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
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
import { MoneyDisplay } from "@/components/money/money-display";
import { PaymentStateBadge } from "@/components/status/payment-state-badge";
import {
  fetchPortalPayments,
  formatTimestamp,
  POP_PROVIDERS,
  portalQueryKeys,
  SUPPORTED_CURRENCIES,
} from "@/components/merchant/portal-api";
import type { PaymentIntent, PaymentIntentStatus } from "@/lib/types";

const PAYMENT_STATUSES: readonly PaymentIntentStatus[] = [
  "CREATED",
  "REQUIRES_ACTION",
  "AUTHORIZING",
  "AUTHORIZED",
  "UNKNOWN_PENDING_RECON",
  "CAPTURED",
  "PARTIALLY_CAPTURED",
  "VOIDED",
  "PARTIALLY_REFUNDED",
  "REFUNDED",
  "FAILED",
] as const;

export default function MerchantPaymentsPage() {
  const router = useRouter();
  const [search, setSearch] = useState("");
  const [statusFilter, setStatusFilter] = useState<string>("ALL");
  const [currencyFilter, setCurrencyFilter] = useState<string>("ALL");
  const [providerFilter, setProviderFilter] = useState<string>("ALL");
  const [limit, setLimit] = useState<number>(25);
  const [offset, setOffset] = useState<number>(0);

  const filters = useMemo(
    () => ({
      search,
      status: statusFilter,
      currency: currencyFilter,
      provider_id: providerFilter,
      limit,
      offset,
    }),
    [search, statusFilter, currencyFilter, providerFilter, limit, offset]
  );

  const { data, isLoading, isError, error, refetch, isFetching } = useQuery({
    queryKey: portalQueryKeys.payments(filters),
    queryFn: () => fetchPortalPayments(filters),
  });

  const columns = useMemo<ColumnDef<PaymentIntent>[]>(
    () => [
      {
        id: "amount",
        header: "Amount",
        cell: ({ row }) => (
          <MoneyDisplay
            amountMinor={row.original.amount_minor}
            currency={row.original.currency}
            includeCode
            className="font-semibold"
          />
        ),
      },
      {
        id: "status",
        header: "Status",
        cell: ({ row }) => <PaymentStateBadge status={row.original.status} />,
      },
      {
        id: "intent_id",
        header: "Payment Intent",
        cell: ({ row }) => (
          <div className="flex flex-col">
            <span className="font-mono text-xs text-foreground">
              {row.original.id}
            </span>
            {row.original.description && (
              <span className="max-w-52 truncate text-xs text-muted-foreground">
                {row.original.description}
              </span>
            )}
          </div>
        ),
      },
      {
        id: "card",
        header: "Card",
        cell: ({ row }) =>
          row.original.card ? (
            <span className="font-mono text-xs">
              {row.original.card.brand} &bull;&bull;&bull;&bull;{" "}
              {row.original.card.last4}
            </span>
          ) : (
            <span className="text-xs text-muted-foreground">—</span>
          ),
      },
      {
        id: "capture_method",
        header: "Capture",
        cell: ({ row }) => (
          <Badge variant="secondary" className="font-mono text-[11px]">
            {row.original.capture_method}
          </Badge>
        ),
      },
      {
        id: "customer_email",
        header: "Customer",
        cell: ({ row }) => (
          <span className="text-xs text-muted-foreground">
            {row.original.customer_email || "—"}
          </span>
        ),
      },
      {
        id: "created_at",
        header: "Created",
        cell: ({ row }) => (
          <span className="font-mono text-xs text-muted-foreground">
            {formatTimestamp(row.original.created_at)}
          </span>
        ),
      },
      {
        id: "inspect",
        header: "",
        cell: ({ row }) => (
          <Button
            variant="ghost"
            size="icon-xs"
            asChild
            onClick={(e) => e.stopPropagation()}
            aria-label={`Inspect payment ${row.original.id}`}
          >
            <Link href={`/dashboard/payments/${row.original.id}`}>
              <ArrowRight className="size-3.5" />
            </Link>
          </Button>
        ),
      },
    ],
    []
  );

  const items = data?.items ?? [];

  // eslint-disable-next-line react-hooks/incompatible-library
  const table = useReactTable({
    data: items,
    columns,
    getCoreRowModel: getCoreRowModel(),
  });

  const hasActiveFilters =
    search.trim().length > 0 ||
    statusFilter !== "ALL" ||
    currencyFilter !== "ALL" ||
    providerFilter !== "ALL";

  function clearFilters() {
    setSearch("");
    setStatusFilter("ALL");
    setCurrencyFilter("ALL");
    setProviderFilter("ALL");
    setOffset(0);
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">
            Payments Explorer
          </h1>
          <p className="text-sm text-muted-foreground">
            Search, filter, and inspect every payment intent, PoP failover
            attempt, and ledger posting.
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

      {/* Filters Toolbar */}
      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-sm font-medium">
            Query &amp; Filters
          </CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
            <div className="relative lg:col-span-2">
              <Search className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted-foreground" />
              <Input
                value={search}
                onChange={(e) => {
                  setSearch(e.target.value);
                  setOffset(0);
                }}
                placeholder="Search intent ID, last4, or customer email..."
                className="pl-8"
                aria-label="Search payments"
                data-testid="payments-search-input"
              />
            </div>

            <Select
              value={statusFilter}
              onValueChange={(val) => {
                setStatusFilter(val);
                setOffset(0);
              }}
            >
              <SelectTrigger
                className="w-full"
                aria-label="Filter by status"
                data-testid="payments-status-filter"
              >
                <SelectValue placeholder="All Statuses" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="ALL">All Statuses</SelectItem>
                {PAYMENT_STATUSES.map((st) => (
                  <SelectItem key={st} value={st}>
                    {st}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>

            <Select
              value={currencyFilter}
              onValueChange={(val) => {
                setCurrencyFilter(val);
                setOffset(0);
              }}
            >
              <SelectTrigger
                className="w-full"
                aria-label="Filter by currency"
                data-testid="payments-currency-filter"
              >
                <SelectValue placeholder="All Currencies" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="ALL">All Currencies</SelectItem>
                {SUPPORTED_CURRENCIES.map((ccy) => (
                  <SelectItem key={ccy} value={ccy}>
                    {ccy}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>

            <Select
              value={providerFilter}
              onValueChange={(val) => {
                setProviderFilter(val);
                setOffset(0);
              }}
            >
              <SelectTrigger
                className="w-full"
                aria-label="Filter by PoP provider"
                data-testid="payments-provider-filter"
              >
                <SelectValue placeholder="All PoP Providers" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="ALL">All PoP Providers</SelectItem>
                {POP_PROVIDERS.map((p) => (
                  <SelectItem key={p.id} value={p.id}>
                    {p.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          {hasActiveFilters && (
            <div className="mt-3 flex justify-end">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={clearFilters}
              >
                <FilterX className="size-3.5" />
                <span>Clear Filters</span>
              </Button>
            </div>
          )}
        </CardContent>
      </Card>

      {isError && (
        <Alert variant="destructive">
          <AlertTriangle className="size-4" />
          <AlertTitle>Failed to load payments</AlertTitle>
          <AlertDescription>
            {error instanceof Error ? error.message : "Unknown API error"}
          </AlertDescription>
        </Alert>
      )}

      {/* Payments Table */}
      <Card>
        <CardContent className="pt-4">
          {isLoading ? (
            <div className="space-y-2.5">
              {Array.from({ length: 6 }).map((_, idx) => (
                <Skeleton key={idx} className="h-12 w-full" />
              ))}
            </div>
          ) : items.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed py-12 text-center">
              <CreditCard className="size-8 text-muted-foreground" />
              <p className="text-sm font-medium">
                {hasActiveFilters
                  ? "No payments match your filters"
                  : "No payment intents recorded"}
              </p>
              <p className="text-xs text-muted-foreground">
                {hasActiveFilters
                  ? "Try clearing or broadening your search criteria."
                  : "Create a Sandbox Payment Link from the sidebar to generate live transactions."}
              </p>
            </div>
          ) : (
            <Table data-testid="payments-explorer-table">
              <TableHeader>
                {table.getHeaderGroups().map((headerGroup) => (
                  <TableRow key={headerGroup.id}>
                    {headerGroup.headers.map((header) => (
                      <TableHead key={header.id}>
                        {header.isPlaceholder
                          ? null
                          : flexRender(
                              header.column.columnDef.header,
                              header.getContext()
                            )}
                      </TableHead>
                    ))}
                  </TableRow>
                ))}
              </TableHeader>
              <TableBody>
                {table.getRowModel().rows.map((row) => (
                  <TableRow
                    key={row.id}
                    className="cursor-pointer"
                    data-testid={`payment-row-${row.original.id}`}
                    onClick={() =>
                      router.push(`/dashboard/payments/${row.original.id}`)
                    }
                  >
                    {row.getVisibleCells().map((cell) => (
                      <TableCell key={cell.id}>
                        {flexRender(
                          cell.column.columnDef.cell,
                          cell.getContext()
                        )}
                      </TableCell>
                    ))}
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}

          {/* Pagination */}
          <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t pt-4 text-xs text-muted-foreground">
            <div className="flex items-center gap-2">
              <span className="font-mono tabular-nums">
                Showing {items.length === 0 ? 0 : offset + 1}&ndash;
                {offset + items.length}
              </span>
              <Select
                value={String(limit)}
                onValueChange={(v) => {
                  setLimit(Number(v));
                  setOffset(0);
                }}
              >
                <SelectTrigger size="sm" aria-label="Rows per page">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="25">25 / page</SelectItem>
                  <SelectItem value="50">50 / page</SelectItem>
                  <SelectItem value="100">100 / page</SelectItem>
                </SelectContent>
              </Select>
            </div>

            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => setOffset((prev) => Math.max(0, prev - limit))}
                disabled={offset === 0 || isFetching}
              >
                <ChevronLeft className="size-3.5" />
                <span>Previous</span>
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => setOffset((prev) => prev + limit)}
                disabled={items.length < limit || isFetching}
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
