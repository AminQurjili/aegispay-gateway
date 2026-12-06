"use client";

import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Flame,
  Network,
  Pencil,
  RefreshCw,
  RotateCcw,
  Zap,
} from "lucide-react";
import { toast } from "sonner";
import { ApiError, apiFetch } from "@/lib/api-client";
import type {
  FaultInjectionRequest,
  PopConnector,
  UpdatePopConnectorRequest,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { useAdminContext } from "@/components/admin/admin-context";
import { ConfirmActionDialog } from "@/components/admin/confirm-action-dialog";
import {
  formatTimestamp,
  getCircuitStateStyle,
  parseNonNegativeInt,
  parsePositiveInt,
} from "@/components/admin/admin-utils";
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { cn } from "@/lib/utils";

interface EditConnectorState {
  priority: string;
  enabled: boolean;
  cost_bps: string;
  cost_fixed_minor: string;
  supported_currencies: string;
}

export default function AdminConnectorsPage() {
  const { canWrite } = useAdminContext();
  const queryClient = useQueryClient();

  const [faultProviderId, setFaultProviderId] = useState("pop_sim_primary");
  const [faultMap, setFaultMap] = useState<Record<string, boolean>>({});

  // Edit modal state
  const [editingConnector, setEditingConnector] = useState<PopConnector | null>(
    null
  );
  const [editState, setEditState] = useState<EditConnectorState>({
    priority: "1",
    enabled: true,
    cost_bps: "150",
    cost_fixed_minor: "15",
    supported_currencies: "USD, EUR, GBP",
  });
  const [editError, setEditError] = useState<string | null>(null);

  // Guardrail confirmations
  const [pendingDisablePatch, setPendingDisablePatch] = useState<{
    connector: PopConnector;
    payload: UpdatePopConnectorRequest;
  } | null>(null);
  const [pendingResetConnector, setPendingResetConnector] =
    useState<PopConnector | null>(null);

  const connectorsQuery = useQuery({
    queryKey: ["admin", "connectors"],
    queryFn: () => apiFetch<PopConnector[]>("/v1/admin/connectors"),
    refetchInterval: 15_000,
  });

  const sortedConnectors = useMemo(() => {
    return (connectorsQuery.data ?? [])
      .slice()
      .sort((a, b) => a.priority - b.priority);
  }, [connectorsQuery.data]);

  const updateMutation = useMutation({
    mutationFn: ({
      providerId,
      payload,
    }: {
      providerId: string;
      payload: UpdatePopConnectorRequest;
    }) =>
      apiFetch<PopConnector>(`/v1/admin/connectors/${providerId}`, {
        method: "PATCH",
        body: payload,
      }),
    onSuccess: (updated) => {
      toast.success(
        `Updated ${updated.display_name} (Priority #${updated.priority}, ${updated.enabled ? "Enabled" : "Disabled"})`
      );
      setEditingConnector(null);
      setPendingDisablePatch(null);
      setEditError(null);
      void queryClient.invalidateQueries({ queryKey: ["admin", "connectors"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "overview"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to update connector";
      setEditError(msg);
      setPendingDisablePatch(null);
      toast.error(msg);
    },
  });

  const resetCbMutation = useMutation({
    mutationFn: (providerId: string) =>
      apiFetch<PopConnector>(
        `/v1/admin/connectors/${providerId}/circuit-breaker/reset`,
        { method: "POST" }
      ),
    onSuccess: (updated) => {
      toast.success(
        `Circuit breaker reset for ${updated.provider_id} (${updated.circuit_state})`
      );
      setPendingResetConnector(null);
      void queryClient.invalidateQueries({ queryKey: ["admin", "connectors"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "overview"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError
          ? err.message
          : "Failed to reset circuit breaker"
      );
      setPendingResetConnector(null);
    },
  });

  const faultMutation = useMutation({
    mutationFn: (payload: FaultInjectionRequest) =>
      apiFetch<FaultInjectionRequest>("/v1/admin/connectors/fault-injection", {
        method: "POST",
        body: payload,
      }),
    onSuccess: (res) => {
      setFaultMap((prev) => ({
        ...prev,
        [res.provider_id]: res.force_503,
      }));
      toast.success(
        res.force_503
          ? `Fault injection ENABLED (HTTP 503) on ${res.provider_id}`
          : `Fault injection CLEARED on ${res.provider_id}`
      );
      void queryClient.invalidateQueries({ queryKey: ["admin", "connectors"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError
          ? err.message
          : "Failed to update pop-simulator fault injection"
      );
    },
  });

  function openEditDialog(connector: PopConnector) {
    setEditingConnector(connector);
    setEditState({
      priority: String(connector.priority),
      enabled: connector.enabled,
      cost_bps: String(connector.cost_bps),
      cost_fixed_minor: String(connector.cost_fixed_minor),
      supported_currencies: connector.supported_currencies.join(", "),
    });
    setEditError(null);
  }

  function handleEditSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editingConnector) return;
    setEditError(null);

    const priority = parsePositiveInt(editState.priority);
    const costBps = parseNonNegativeInt(editState.cost_bps);
    const costFixedMinor = parseNonNegativeInt(editState.cost_fixed_minor);
    const currencies = editState.supported_currencies
      .split(",")
      .map((s) => s.trim().toUpperCase())
      .filter((s) => s.length > 0);

    if (priority === null) {
      setEditError("Priority must be a positive integer (> 0).");
      return;
    }
    if (costBps === null || costFixedMinor === null) {
      setEditError("Cost BPS and fixed cost must be non-negative integers.");
      return;
    }
    if (currencies.length === 0) {
      setEditError("Provide at least one supported ISO 4217 currency code.");
      return;
    }

    const payload: UpdatePopConnectorRequest = {
      priority,
      enabled: editState.enabled,
      cost_bps: costBps,
      cost_fixed_minor: costFixedMinor,
      supported_currencies: currencies,
    };

    if (editingConnector.enabled && !editState.enabled) {
      setPendingDisablePatch({
        connector: editingConnector,
        payload,
      });
      return;
    }

    updateMutation.mutate({
      providerId: editingConnector.provider_id,
      payload,
    });
  }

  const activeFault = faultMap[faultProviderId] ?? false;

  return (
    <div className="space-y-6" data-testid="admin-connectors-page">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            PoP Connectors &amp; Routing Control
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Manage processor priority order, Valkey circuit breakers, cost
            schedules, and live simulator fault injection.
          </p>
        </div>

        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => connectorsQuery.refetch()}
          disabled={connectorsQuery.isFetching}
        >
          <RefreshCw
            className={cn(
              "size-3.5",
              connectorsQuery.isFetching && "animate-spin"
            )}
          />
          <span>Refresh Telemetry</span>
        </Button>
      </div>

      {/* Local-Dev Fault Injection Control Panel */}
      <Card
        className={cn(
          "border-amber-500/35 bg-gradient-to-r from-[#14110B] via-[#11151F] to-[#11151F]",
          activeFault && "border-rose-500/50"
        )}
        data-testid="fault-injection-panel"
      >
        <CardHeader className="border-b border-border/50">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <div className="flex size-8 items-center justify-center rounded-lg border border-amber-500/40 bg-amber-500/15 text-amber-400">
                <Flame className="size-4" />
              </div>
              <div>
                <CardTitle className="text-base text-amber-100">
                  Local Sandbox Fault Injection (HTTP 503 Simulator)
                </CardTitle>
                <CardDescription className="text-slate-400">
                  Force upstream HTTP 503 responses on simulator PoPs to test
                  circuit-breaker tripping and automatic cascading failover.
                </CardDescription>
              </div>
            </div>
            <Badge
              variant="outline"
              className={cn(
                "font-mono text-xs",
                activeFault
                  ? "border-rose-500/50 bg-rose-500/20 text-rose-300"
                  : "border-emerald-500/35 bg-emerald-500/15 text-emerald-300"
              )}
            >
              {activeFault ? "503 FAULT ACTIVE" : "NOMINAL (200 OK)"}
            </Badge>
          </div>
        </CardHeader>
        <CardContent className="flex flex-wrap items-center justify-between gap-4 pt-4">
          <div className="flex flex-wrap items-center gap-3">
            <Label htmlFor="fault-provider-select" className="text-xs text-slate-300">
              Target Simulator PoP
            </Label>
            <Select value={faultProviderId} onValueChange={setFaultProviderId}>
              <SelectTrigger
                id="fault-provider-select"
                className="w-52 font-mono text-xs"
                data-testid="fault-provider-select"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="pop_sim_primary">pop_sim_primary</SelectItem>
                <SelectItem value="pop_sim_backup">pop_sim_backup</SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="flex items-center gap-3">
            <div className="flex items-center gap-2 rounded-lg border border-border/60 bg-background/40 px-3 py-1.5">
              <Zap
                className={cn(
                  "size-3.5",
                  activeFault ? "text-rose-400" : "text-slate-400"
                )}
              />
              <span className="font-mono text-xs">
                force_503 ({faultProviderId})
              </span>
              <Switch
                checked={activeFault}
                disabled={!canWrite || faultMutation.isPending}
                onCheckedChange={(checked) =>
                  faultMutation.mutate({
                    provider_id: faultProviderId,
                    force_503: checked,
                  })
                }
                aria-label={`Toggle force_503 fault injection for ${faultProviderId}`}
                data-testid="fault-injection-switch"
              />
            </div>
            <Button
              type="button"
              size="sm"
              variant={activeFault ? "outline" : "destructive"}
              disabled={!canWrite || faultMutation.isPending}
              onClick={() =>
                faultMutation.mutate({
                  provider_id: faultProviderId,
                  force_503: !activeFault,
                })
              }
              data-testid="fault-injection-toggle-btn"
            >
              {faultMutation.isPending
                ? "Applying..."
                : activeFault
                  ? "Restore Healthy (Clear 503)"
                  : "Inject HTTP 503"}
            </Button>
          </div>
        </CardContent>
      </Card>

      {/* Connector Cards */}
      {connectorsQuery.isLoading ? (
        <div className="grid gap-4 md:grid-cols-3" data-testid="connectors-loading">
          {Array.from({ length: 3 }).map((_, i) => (
            <Skeleton key={i} className="h-52 rounded-xl" />
          ))}
        </div>
      ) : connectorsQuery.isError ? (
        <Alert variant="destructive">
          <AlertTriangle className="size-4" />
          <AlertTitle>Failed to load PoP connectors</AlertTitle>
          <AlertDescription>
            {connectorsQuery.error instanceof Error
              ? connectorsQuery.error.message
              : "Unable to query /v1/admin/connectors"}
          </AlertDescription>
        </Alert>
      ) : sortedConnectors.length === 0 ? (
        <Card>
          <CardContent className="p-8 text-center text-sm text-muted-foreground">
            No upstream PoP connectors registered in database.
          </CardContent>
        </Card>
      ) : (
        <>
          <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
            {sortedConnectors.map((connector) => {
              const cbStyle = getCircuitStateStyle(connector.circuit_state);
              const isFaulted = faultMap[connector.provider_id] === true;

              return (
                <Card
                  key={connector.id}
                  data-testid={`connector-card-${connector.provider_id}`}
                  className={cn(
                    connector.circuit_state === "OPEN" &&
                      "border-rose-500/45 ring-rose-500/20",
                    !connector.enabled && "opacity-75"
                  )}
                >
                  <CardHeader className="border-b border-border/50 pb-3">
                    <div className="flex items-start justify-between gap-2">
                      <div>
                        <div className="flex items-center gap-2">
                          <Badge variant="secondary" className="font-mono text-xs">
                            Priority #{connector.priority}
                          </Badge>
                          <Badge
                            variant={connector.enabled ? "default" : "outline"}
                            className="font-mono text-[10px]"
                          >
                            {connector.enabled ? "ENABLED" : "DISABLED"}
                          </Badge>
                        </div>
                        <CardTitle className="mt-2 text-base">
                          {connector.display_name}
                        </CardTitle>
                        <CardDescription className="font-mono text-xs">
                          {connector.provider_id}
                        </CardDescription>
                      </div>

                      <Badge
                        variant="outline"
                        className={cn(
                          "gap-1.5 font-mono text-[11px]",
                          cbStyle.badgeClass
                        )}
                        data-testid={`cb-state-${connector.provider_id}`}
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
                  </CardHeader>

                  <CardContent className="space-y-3 pt-4 text-xs">
                    <div className="flex items-center justify-between">
                      <span className="text-muted-foreground">
                        Supported Currencies
                      </span>
                      <div className="flex flex-wrap justify-end gap-1">
                        {connector.supported_currencies.map((ccy) => (
                          <Badge
                            key={ccy}
                            variant="outline"
                            className="font-mono text-[10px]"
                          >
                            {ccy}
                          </Badge>
                        ))}
                      </div>
                    </div>

                    <div className="flex items-center justify-between">
                      <span className="text-muted-foreground">
                        Upstream Cost
                      </span>
                      <span className="font-mono">
                        {connector.cost_bps} bps +{" "}
                        <MoneyDisplay
                          amountMinor={connector.cost_fixed_minor}
                          currency="USD"
                        />
                      </span>
                    </div>

                    <div className="flex items-center justify-between">
                      <span className="text-muted-foreground">
                        Consecutive Failures
                      </span>
                      <span
                        className={cn(
                          "font-mono font-semibold",
                          connector.consecutive_failures > 0 && "text-amber-400"
                        )}
                      >
                        {connector.consecutive_failures}
                      </span>
                    </div>

                    {isFaulted && (
                      <div className="rounded-md border border-rose-500/40 bg-rose-500/12 px-2.5 py-1.5 font-mono text-[11px] text-rose-300">
                        Fault injection active: simulator returning HTTP 503
                      </div>
                    )}

                    {connector.last_error && (
                      <div className="rounded-md border border-rose-500/25 bg-rose-500/10 px-2.5 py-1.5 font-mono text-[11px] text-rose-300 break-words">
                        Last Error: {connector.last_error}
                      </div>
                    )}

                    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-3">
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={!canWrite}
                        onClick={() => openEditDialog(connector)}
                        data-testid={`edit-connector-btn-${connector.provider_id}`}
                      >
                        <Pencil className="size-3.5" />
                        <span>Configure</span>
                      </Button>

                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        disabled={!canWrite || resetCbMutation.isPending}
                        onClick={() => setPendingResetConnector(connector)}
                        data-testid={`reset-cb-btn-${connector.provider_id}`}
                      >
                        <RotateCcw className="size-3.5" />
                        <span>Reset Circuit Breaker</span>
                      </Button>
                    </div>
                  </CardContent>
                </Card>
              );
            })}
          </div>

          {/* Detailed Routing Table */}
          <Card>
            <CardHeader className="border-b border-border/60">
              <CardTitle className="flex items-center gap-2 text-base">
                <Network className="size-4 text-emerald-400" />
                Routing Matrix &amp; Breaker Telemetry
              </CardTitle>
            </CardHeader>
            <CardContent className="pt-4">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>Priority</TableHead>
                    <TableHead>Provider</TableHead>
                    <TableHead>Enabled</TableHead>
                    <TableHead>Circuit State</TableHead>
                    <TableHead>Failures</TableHead>
                    <TableHead>Opened At</TableHead>
                    <TableHead>Updated</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {sortedConnectors.map((c) => {
                    const cbStyle = getCircuitStateStyle(c.circuit_state);
                    return (
                      <TableRow key={c.id}>
                        <TableCell className="font-mono font-semibold">
                          #{c.priority}
                        </TableCell>
                        <TableCell>
                          <div className="font-medium">{c.display_name}</div>
                          <div className="font-mono text-xs text-muted-foreground">
                            {c.provider_id}
                          </div>
                        </TableCell>
                        <TableCell>
                          <Badge
                            variant={c.enabled ? "secondary" : "outline"}
                            className="font-mono text-[11px]"
                          >
                            {c.enabled ? "ACTIVE" : "DISABLED"}
                          </Badge>
                        </TableCell>
                        <TableCell>
                          <Badge
                            variant="outline"
                            className={cn(
                              "gap-1.5 font-mono text-[11px]",
                              cbStyle.badgeClass
                            )}
                          >
                            <span
                              className={cn(
                                "size-1.5 rounded-full",
                                cbStyle.dotClass
                              )}
                            />
                            {cbStyle.label}
                          </Badge>
                        </TableCell>
                        <TableCell className="font-mono">
                          {c.consecutive_failures}
                        </TableCell>
                        <TableCell className="font-mono text-xs text-muted-foreground">
                          {formatTimestamp(c.opened_at)}
                        </TableCell>
                        <TableCell className="font-mono text-xs text-muted-foreground">
                          {formatTimestamp(c.updated_at)}
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            </CardContent>
          </Card>
        </>
      )}

      {/* Edit Connector Config Dialog */}
      <Dialog
        open={editingConnector !== null}
        onOpenChange={(open) => {
          if (!open) setEditingConnector(null);
        }}
      >
        <DialogContent
          className="sm:max-w-md"
          data-testid="edit-connector-dialog"
        >
          <DialogHeader>
            <DialogTitle>Configure PoP Connector</DialogTitle>
            <DialogDescription>
              {editingConnector
                ? `${editingConnector.display_name} (${editingConnector.provider_id})`
                : ""}
            </DialogDescription>
          </DialogHeader>

          {editingConnector && (
            <form onSubmit={handleEditSubmit} className="space-y-4">
              {editError && (
                <Alert variant="destructive">
                  <AlertTriangle className="size-4" />
                  <AlertDescription>{editError}</AlertDescription>
                </Alert>
              )}

              <div className="flex items-center justify-between rounded-lg border border-border/70 bg-muted/30 px-3 py-2.5">
                <div>
                  <Label htmlFor="edit-connector-enabled">
                    Connector Enabled
                  </Label>
                  <p className="text-xs text-muted-foreground">
                    Include in live payment routing candidates
                  </p>
                </div>
                <Switch
                  id="edit-connector-enabled"
                  checked={editState.enabled}
                  onCheckedChange={(checked) =>
                    setEditState((prev) => ({ ...prev, enabled: checked }))
                  }
                  data-testid="edit-connector-enabled-switch"
                />
              </div>

              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1.5">
                  <Label htmlFor="edit-connector-priority">Priority</Label>
                  <Input
                    id="edit-connector-priority"
                    type="number"
                    min={1}
                    step={1}
                    required
                    value={editState.priority}
                    onChange={(e) =>
                      setEditState((prev) => ({
                        ...prev,
                        priority: e.target.value,
                      }))
                    }
                    className="font-mono"
                    data-testid="edit-connector-priority"
                  />
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="edit-connector-cost-bps">Cost (bps)</Label>
                  <Input
                    id="edit-connector-cost-bps"
                    type="number"
                    min={0}
                    step={1}
                    required
                    value={editState.cost_bps}
                    onChange={(e) =>
                      setEditState((prev) => ({
                        ...prev,
                        cost_bps: e.target.value,
                      }))
                    }
                    className="font-mono"
                  />
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="edit-connector-cost-fixed">
                    Fixed (minor)
                  </Label>
                  <Input
                    id="edit-connector-cost-fixed"
                    type="number"
                    min={0}
                    step={1}
                    required
                    value={editState.cost_fixed_minor}
                    onChange={(e) =>
                      setEditState((prev) => ({
                        ...prev,
                        cost_fixed_minor: e.target.value,
                      }))
                    }
                    className="font-mono"
                  />
                </div>
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="edit-connector-currencies">
                  Supported Currencies (comma-separated)
                </Label>
                <Input
                  id="edit-connector-currencies"
                  value={editState.supported_currencies}
                  onChange={(e) =>
                    setEditState((prev) => ({
                      ...prev,
                      supported_currencies: e.target.value,
                    }))
                  }
                  placeholder="USD, EUR, GBP"
                  className="font-mono"
                />
              </div>

              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setEditingConnector(null)}
                  disabled={updateMutation.isPending}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  variant={
                    editingConnector.enabled && !editState.enabled
                      ? "destructive"
                      : "default"
                  }
                  disabled={updateMutation.isPending}
                  data-testid="edit-connector-save-btn"
                >
                  {updateMutation.isPending ? "Saving..." : "Save Routing"}
                </Button>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>

      {/* Confirmation Guardrail for Disabling PoP */}
      <ConfirmActionDialog
        open={pendingDisablePatch !== null}
        onOpenChange={(open) => {
          if (!open) setPendingDisablePatch(null);
        }}
        title={
          pendingDisablePatch
            ? `Disable PoP "${pendingDisablePatch.connector.display_name}"?`
            : "Disable PoP Connector?"
        }
        description="You are about to remove this upstream PoP connector from active routing."
        impactSummary="Payment intents will immediately bypass this PoP. If no remaining enabled PoP supports a merchant's currency or auto-failover is disabled, checkout authorizations may fail with NO_ROUTE_AVAILABLE."
        confirmLabel="Confirm Disable PoP"
        variant="destructive"
        isPending={updateMutation.isPending}
        testId="confirm-disable-pop-dialog"
        onConfirm={() => {
          if (!pendingDisablePatch) return;
          updateMutation.mutate({
            providerId: pendingDisablePatch.connector.provider_id,
            payload: pendingDisablePatch.payload,
          });
        }}
      />

      {/* Confirmation Guardrail for Resetting Circuit Breaker */}
      <ConfirmActionDialog
        open={pendingResetConnector !== null}
        onOpenChange={(open) => {
          if (!open) setPendingResetConnector(null);
        }}
        title={
          pendingResetConnector
            ? `Reset Circuit Breaker for ${pendingResetConnector.provider_id}?`
            : "Reset Circuit Breaker?"
        }
        description="This manually closes the Valkey circuit breaker and resets consecutive failure counters to zero."
        impactSummary="Traffic will immediately resume routing to this PoP. Ensure the upstream processor outage or fault-injection rule has been resolved to avoid cascading timeouts."
        confirmLabel="Reset Circuit Breaker"
        variant="warning"
        isPending={resetCbMutation.isPending}
        testId="confirm-reset-cb-dialog"
        onConfirm={() => {
          if (!pendingResetConnector) return;
          resetCbMutation.mutate(pendingResetConnector.provider_id);
        }}
      />
    </div>
  );
}
