"use client";

import { Fragment, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  FileClock,
  RefreshCw,
  Search,
  ShieldCheck,
} from "lucide-react";
import { apiFetch } from "@/lib/api-client";
import type { AuditLogEntry } from "@/lib/types";
import { formatTimestamp, isRecord } from "@/components/admin/admin-utils";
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

const AUDIT_PAGE_SIZE = 50;

const KNOWN_ACTIONS = [
  "ALL",
  "merchant.created",
  "merchant.updated",
  "connector.config_updated",
  "connector.circuit_breaker_reset",
  "connector.fault_injection_updated",
  "recon.inquiry_pending",
  "recon.inquiry_resolved",
  "recon.manual_resolved",
] as const;

const RESOURCE_TYPES = [
  "ALL",
  "merchant",
  "pop_config",
  "pop_simulator",
  "payment_intent",
] as const;

function getActionBadgeClass(action: string): string {
  if (action.includes("fault_injection") || action.includes("suspended")) {
    return "border-rose-500/40 bg-rose-500/15 text-rose-300";
  }
  if (action.includes("created") || action.includes("resolved")) {
    return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
  }
  if (action.includes("reset") || action.includes("updated")) {
    return "border-amber-500/40 bg-amber-500/15 text-amber-300";
  }
  return "border-sky-500/40 bg-sky-500/15 text-sky-300";
}

function AuditDiffInspector({ entry }: { entry: AuditLogEntry }) {
  const hasBeforeAfter =
    isRecord(entry.diff) &&
    ("before" in entry.diff || "after" in entry.diff);

  return (
    <div
      className="space-y-3 rounded-lg border border-border/70 bg-[#090B10] p-4 text-xs text-slate-100"
      data-testid={`audit-diff-${entry.id}`}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 font-mono text-[11px] text-slate-400">
        <div className="flex flex-wrap items-center gap-3">
          <span>
            Audit ID: <strong className="text-slate-200">{entry.id}</strong>
          </span>
          {entry.actor_user_id && (
            <span>
              Actor UUID:{" "}
              <strong className="text-slate-200">{entry.actor_user_id}</strong>
            </span>
          )}
        </div>
        {entry.actor_user_agent && (
          <span className="max-w-md truncate">
            UA: {entry.actor_user_agent}
          </span>
        )}
      </div>

      {hasBeforeAfter ? (
        <div className="grid gap-3 md:grid-cols-2">
          <div className="rounded-lg border border-rose-500/25 bg-[#11151F] p-3">
            <div className="mb-1.5 font-mono text-[10px] font-semibold uppercase tracking-wider text-rose-300">
              Before State
            </div>
            <pre className="overflow-x-auto font-mono text-xs leading-relaxed text-slate-200">
              {JSON.stringify(entry.diff.before ?? null, null, 2)}
            </pre>
          </div>
          <div className="rounded-lg border border-emerald-500/25 bg-[#11151F] p-3">
            <div className="mb-1.5 font-mono text-[10px] font-semibold uppercase tracking-wider text-emerald-300">
              After State
            </div>
            <pre className="overflow-x-auto font-mono text-xs leading-relaxed text-slate-200">
              {JSON.stringify(entry.diff.after ?? null, null, 2)}
            </pre>
          </div>
        </div>
      ) : (
        <div className="rounded-lg border border-slate-800 bg-[#11151F] p-3">
          <div className="mb-1.5 font-mono text-[10px] font-semibold uppercase tracking-wider text-amber-300">
            Structured Audit Payload
          </div>
          <pre className="overflow-x-auto font-mono text-xs leading-relaxed text-slate-200">
            {JSON.stringify(entry.diff, null, 2)}
          </pre>
        </div>
      )}
    </div>
  );
}

export default function AdminAuditLogsPage() {
  const [actionFilter, setActionFilter] = useState<string>("ALL");
  const [resourceTypeFilter, setResourceTypeFilter] = useState<string>("ALL");
  const [textFilter, setTextFilter] = useState("");
  const [offset, setOffset] = useState(0);
  const [expandedId, setExpandedId] = useState<string | null>(null);

  const auditQuery = useQuery({
    queryKey: [
      "admin",
      "audit-logs",
      actionFilter,
      resourceTypeFilter,
      offset,
    ],
    queryFn: () => {
      const params = new URLSearchParams();
      if (actionFilter !== "ALL") {
        params.set("action", actionFilter);
      }
      if (resourceTypeFilter !== "ALL") {
        params.set("resource_type", resourceTypeFilter);
      }
      params.set("limit", String(AUDIT_PAGE_SIZE));
      params.set("offset", String(offset));
      return apiFetch<AuditLogEntry[]>(
        `/v1/admin/audit-logs?${params.toString()}`
      );
    },
  });

  const filteredEntries = useMemo(() => {
    const rows = auditQuery.data ?? [];
    const term = textFilter.trim().toLowerCase();
    if (!term) return rows;
    return rows.filter(
      (row) =>
        row.action.toLowerCase().includes(term) ||
        row.resource_type.toLowerCase().includes(term) ||
        (row.resource_id?.toLowerCase().includes(term) ?? false) ||
        row.actor_role.toLowerCase().includes(term) ||
        (row.actor_ip?.toLowerCase().includes(term) ?? false) ||
        JSON.stringify(row.diff).toLowerCase().includes(term)
    );
  }, [auditQuery.data, textFilter]);

  return (
    <div className="space-y-6" data-testid="admin-audit-page">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            Immutable Security Audit Logs
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Append-only cryptographic record of every Back Office mutation,
            merchant suspension, PoP routing edit, and manual reconciliation.
          </p>
        </div>

        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => auditQuery.refetch()}
          disabled={auditQuery.isFetching}
        >
          <RefreshCw
            className={cn(
              "size-3.5",
              auditQuery.isFetching && "animate-spin"
            )}
          />
          <span>Refresh Stream</span>
        </Button>
      </div>

      {/* Filters */}
      <Card>
        <CardContent className="flex flex-wrap items-center gap-3 pt-0">
          <div className="relative min-w-56 flex-1">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={textFilter}
              onChange={(e) => setTextFilter(e.target.value)}
              placeholder="Search resource ID, actor IP, diff JSON..."
              className="pl-8 font-mono text-xs"
              aria-label="Filter loaded audit logs"
              data-testid="audit-search-input"
            />
          </div>

          <Select
            value={actionFilter}
            onValueChange={(v) => {
              setActionFilter(v);
              setOffset(0);
              setExpandedId(null);
            }}
          >
            <SelectTrigger
              className="w-56 font-mono text-xs"
              aria-label="Filter by audit action"
              data-testid="audit-action-filter"
            >
              <SelectValue placeholder="Filter Action" />
            </SelectTrigger>
            <SelectContent>
              {KNOWN_ACTIONS.map((action) => (
                <SelectItem key={action} value={action}>
                  {action === "ALL" ? "All Actions" : action}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          <Select
            value={resourceTypeFilter}
            onValueChange={(v) => {
              setResourceTypeFilter(v);
              setOffset(0);
              setExpandedId(null);
            }}
          >
            <SelectTrigger
              className="w-44 font-mono text-xs"
              aria-label="Filter by resource type"
              data-testid="audit-resource-filter"
            >
              <SelectValue placeholder="Resource Type" />
            </SelectTrigger>
            <SelectContent>
              {RESOURCE_TYPES.map((rt) => (
                <SelectItem key={rt} value={rt}>
                  {rt === "ALL" ? "All Resources" : rt}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </CardContent>
      </Card>

      {/* Stream Table */}
      <Card>
        <CardHeader className="border-b border-border/60">
          <CardTitle className="flex items-center gap-2 text-base">
            <ShieldCheck className="size-4 text-emerald-400" />
            Chronological Audit Stream
          </CardTitle>
          <CardDescription>
            Click any audit row to expand the structured JSON Before/After diff.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-4">
          {auditQuery.isLoading ? (
            <div className="space-y-2.5" data-testid="audit-loading">
              {Array.from({ length: 6 }).map((_, i) => (
                <Skeleton key={i} className="h-11 w-full rounded-lg" />
              ))}
            </div>
          ) : auditQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Failed to load audit logs</AlertTitle>
              <AlertDescription>
                {auditQuery.error instanceof Error
                  ? auditQuery.error.message
                  : "Unable to query /v1/admin/audit-logs"}
              </AlertDescription>
            </Alert>
          ) : filteredEntries.length === 0 ? (
            <div className="flex flex-col items-center gap-2 rounded-lg border border-dashed p-10 text-center text-sm text-muted-foreground">
              <FileClock className="size-6 text-muted-foreground/60" />
              <span>No audit log entries match the selected filters.</span>
            </div>
          ) : (
            <>
              <Table data-testid="audit-logs-table">
                <TableHeader>
                  <TableRow>
                    <TableHead className="w-8" />
                    <TableHead>Timestamp</TableHead>
                    <TableHead>Actor Role</TableHead>
                    <TableHead>Action</TableHead>
                    <TableHead>Resource Type</TableHead>
                    <TableHead>Resource ID</TableHead>
                    <TableHead>IP Address</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {filteredEntries.map((entry) => {
                    const isExpanded = expandedId === entry.id;
                    return (
                      <Fragment key={entry.id}>
                        <TableRow
                          className="cursor-pointer"
                          onClick={() =>
                            setExpandedId(isExpanded ? null : entry.id)
                          }
                          aria-expanded={isExpanded}
                          data-testid={`audit-row-${entry.id}`}
                        >
                          <TableCell>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon-xs"
                              aria-label={
                                isExpanded
                                  ? "Collapse audit diff"
                                  : "Expand audit diff"
                              }
                            >
                              {isExpanded ? (
                                <ChevronDown className="size-4" />
                              ) : (
                                <ChevronRight className="size-4" />
                              )}
                            </Button>
                          </TableCell>
                          <TableCell className="font-mono text-xs text-muted-foreground">
                            {formatTimestamp(entry.created_at)}
                          </TableCell>
                          <TableCell>
                            <Badge
                              variant="outline"
                              className="font-mono text-[11px]"
                            >
                              {entry.actor_role}
                            </Badge>
                          </TableCell>
                          <TableCell>
                            <Badge
                              variant="outline"
                              className={cn(
                                "font-mono text-[11px]",
                                getActionBadgeClass(entry.action)
                              )}
                            >
                              {entry.action}
                            </Badge>
                          </TableCell>
                          <TableCell className="font-mono text-xs">
                            {entry.resource_type}
                          </TableCell>
                          <TableCell className="font-mono text-xs text-muted-foreground">
                            {entry.resource_id ?? "—"}
                          </TableCell>
                          <TableCell className="font-mono text-xs text-muted-foreground">
                            {entry.actor_ip ?? "internal"}
                          </TableCell>
                        </TableRow>
                        {isExpanded && (
                          <TableRow className="hover:bg-transparent">
                            <TableCell colSpan={7} className="p-2">
                              <AuditDiffInspector entry={entry} />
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
                  Showing {filteredEntries.length} records (offset {offset})
                </span>
                <div className="flex items-center gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={offset === 0}
                    onClick={() =>
                      setOffset((prev) => Math.max(0, prev - AUDIT_PAGE_SIZE))
                    }
                  >
                    Previous
                  </Button>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={(auditQuery.data?.length ?? 0) < AUDIT_PAGE_SIZE}
                    onClick={() => setOffset((prev) => prev + AUDIT_PAGE_SIZE)}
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
