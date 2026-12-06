"use client";

import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Building2,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  ShieldAlert,
} from "lucide-react";
import { toast } from "sonner";
import { ApiError, apiFetch } from "@/lib/api-client";
import type {
  CreateMerchantRequest,
  CreateMerchantResponse,
  MerchantSettings,
  SupportedCurrency,
  UpdateMerchantAdminRequest,
} from "@/lib/types";
import { MoneyDisplay } from "@/components/money/money-display";
import { useAdminContext } from "@/components/admin/admin-context";
import { ConfirmActionDialog } from "@/components/admin/confirm-action-dialog";
import {
  formatTimestamp,
  getMerchantStatusStyle,
  parseNonNegativeInt,
  slugifyMerchantName,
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
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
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

const CURRENCIES: SupportedCurrency[] = ["USD", "EUR", "GBP", "AED", "KWD", "JPY"];

type StatusFilter = "ALL" | MerchantSettings["status"];

interface CreateFormState {
  name: string;
  slug: string;
  slugTouched: boolean;
  default_currency: SupportedCurrency;
  fee_bps: string;
  fee_fixed_minor: string;
  auto_failover_enabled: boolean;
  owner_email: string;
  owner_password: string;
}

const INITIAL_CREATE_FORM: CreateFormState = {
  name: "",
  slug: "",
  slugTouched: false,
  default_currency: "USD",
  fee_bps: "250",
  fee_fixed_minor: "30",
  auto_failover_enabled: true,
  owner_email: "",
  owner_password: "",
};

interface EditFormState {
  status: MerchantSettings["status"];
  fee_bps: string;
  fee_fixed_minor: string;
  auto_failover_enabled: boolean;
}

export default function AdminMerchantsPage() {
  const { canWrite } = useAdminContext();
  const queryClient = useQueryClient();

  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("ALL");

  // Create modal state
  const [createOpen, setCreateOpen] = useState(false);
  const [createForm, setCreateForm] = useState<CreateFormState>(INITIAL_CREATE_FORM);
  const [createError, setCreateError] = useState<string | null>(null);

  // Edit drawer state
  const [editingMerchant, setEditingMerchant] = useState<MerchantSettings | null>(null);
  const [editForm, setEditForm] = useState<EditFormState>({
    status: "ACTIVE",
    fee_bps: "250",
    fee_fixed_minor: "30",
    auto_failover_enabled: true,
  });
  const [editError, setEditError] = useState<string | null>(null);
  const [pendingSuspendPayload, setPendingSuspendPayload] = useState<{
    merchant: MerchantSettings;
    payload: UpdateMerchantAdminRequest;
  } | null>(null);

  const merchantsQuery = useQuery({
    queryKey: ["admin", "merchants"],
    queryFn: () =>
      apiFetch<MerchantSettings[]>("/v1/admin/merchants?limit=200&offset=0"),
  });

  const createMutation = useMutation({
    mutationFn: (payload: CreateMerchantRequest) =>
      apiFetch<CreateMerchantResponse>("/v1/admin/merchants", {
        method: "POST",
        body: payload,
      }),
    onSuccess: (res) => {
      toast.success(
        `Provisioned merchant "${res.merchant.name}" (${res.owner_user.email})`
      );
      setCreateOpen(false);
      setCreateForm(INITIAL_CREATE_FORM);
      setCreateError(null);
      void queryClient.invalidateQueries({ queryKey: ["admin", "merchants"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "overview"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to create merchant";
      setCreateError(msg);
      toast.error(msg);
    },
  });

  const updateMutation = useMutation({
    mutationFn: ({
      id,
      payload,
    }: {
      id: string;
      payload: UpdateMerchantAdminRequest;
    }) =>
      apiFetch<MerchantSettings>(`/v1/admin/merchants/${id}`, {
        method: "PATCH",
        body: payload,
      }),
    onSuccess: (updated) => {
      toast.success(
        `Updated ${updated.name} (${updated.status}, ${updated.fee_bps} bps)`
      );
      setPendingSuspendPayload(null);
      setEditingMerchant(null);
      setEditError(null);
      void queryClient.invalidateQueries({ queryKey: ["admin", "merchants"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "overview"] });
      void queryClient.invalidateQueries({ queryKey: ["admin", "audit-logs"] });
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to update merchant";
      setEditError(msg);
      setPendingSuspendPayload(null);
      toast.error(msg);
    },
  });

  const filteredMerchants = useMemo(() => {
    const rows = merchantsQuery.data ?? [];
    const term = searchQuery.trim().toLowerCase();
    return rows.filter((m) => {
      if (statusFilter !== "ALL" && m.status !== statusFilter) return false;
      if (!term) return true;
      return (
        m.name.toLowerCase().includes(term) ||
        m.slug.toLowerCase().includes(term) ||
        m.id.toLowerCase().includes(term)
      );
    });
  }, [merchantsQuery.data, searchQuery, statusFilter]);

  function openEditDrawer(merchant: MerchantSettings) {
    setEditingMerchant(merchant);
    setEditForm({
      status: merchant.status,
      fee_bps: String(merchant.fee_bps),
      fee_fixed_minor: String(merchant.fee_fixed_minor),
      auto_failover_enabled: merchant.auto_failover_enabled,
    });
    setEditError(null);
  }

  function handleCreateSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setCreateError(null);

    const name = createForm.name.trim();
    const slug = createForm.slug.trim();
    const email = createForm.owner_email.trim();
    const password = createForm.owner_password;
    const feeBps = parseNonNegativeInt(createForm.fee_bps);
    const feeFixedMinor = parseNonNegativeInt(createForm.fee_fixed_minor);

    if (!name || !slug) {
      setCreateError("Merchant name and URL slug are required.");
      return;
    }
    if (!/^[a-z0-9-]+$/.test(slug)) {
      setCreateError(
        "Slug must contain only lowercase letters, numbers, and hyphens."
      );
      return;
    }
    if (!email || !email.includes("@")) {
      setCreateError("A valid initial owner email address is required.");
      return;
    }
    if (password.length < 8) {
      setCreateError("Initial owner password must be at least 8 characters.");
      return;
    }
    if (feeBps === null || feeFixedMinor === null) {
      setCreateError("Fee BPS and fixed minor fee must be non-negative integers.");
      return;
    }

    createMutation.mutate({
      name,
      slug,
      default_currency: createForm.default_currency,
      fee_bps: feeBps,
      fee_fixed_minor: feeFixedMinor,
      auto_failover_enabled: createForm.auto_failover_enabled,
      owner_email: email,
      owner_password: password,
    });
  }

  function handleEditSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!editingMerchant) return;
    setEditError(null);

    const feeBps = parseNonNegativeInt(editForm.fee_bps);
    const feeFixedMinor = parseNonNegativeInt(editForm.fee_fixed_minor);
    if (feeBps === null || feeFixedMinor === null) {
      setEditError("Fee BPS and fixed minor fee must be non-negative integers.");
      return;
    }

    const payload: UpdateMerchantAdminRequest = {
      status: editForm.status,
      fee_bps: feeBps,
      fee_fixed_minor: feeFixedMinor,
      auto_failover_enabled: editForm.auto_failover_enabled,
    };

    if (
      editForm.status === "SUSPENDED" &&
      editingMerchant.status !== "SUSPENDED"
    ) {
      setPendingSuspendPayload({
        merchant: editingMerchant,
        payload,
      });
      return;
    }

    updateMutation.mutate({ id: editingMerchant.id, payload });
  }

  const createFixedPreview = parseNonNegativeInt(createForm.fee_fixed_minor);
  const editFixedPreview = parseNonNegativeInt(editForm.fee_fixed_minor);

  return (
    <div className="space-y-6" data-testid="admin-merchants-page">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            Merchants Directory &amp; Risk Controls
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            Provision tenant accounts, configure pricing schedules, toggle PoP
            failover, and enforce merchant suspensions.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => merchantsQuery.refetch()}
            disabled={merchantsQuery.isFetching}
          >
            <RefreshCw
              className={cn(
                "size-3.5",
                merchantsQuery.isFetching && "animate-spin"
              )}
            />
            <span>Refresh</span>
          </Button>
          <Button
            type="button"
            disabled={!canWrite}
            onClick={() => {
              setCreateError(null);
              setCreateOpen(true);
            }}
            data-testid="create-merchant-open-btn"
          >
            <Plus className="size-4" />
            <span>Create Merchant</span>
          </Button>
        </div>
      </div>

      {/* Filters */}
      <Card>
        <CardContent className="flex flex-wrap items-center gap-3 pt-0">
          <div className="relative min-w-60 flex-1">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Search by merchant name, slug, or UUID..."
              className="pl-8"
              aria-label="Search merchants"
              data-testid="merchant-search-input"
            />
          </div>

          <Select
            value={statusFilter}
            onValueChange={(v) => setStatusFilter(v as StatusFilter)}
          >
            <SelectTrigger
              className="w-44"
              aria-label="Filter merchants by status"
              data-testid="merchant-status-filter"
            >
              <SelectValue placeholder="Status" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="ALL">All Statuses</SelectItem>
              <SelectItem value="ACTIVE">ACTIVE</SelectItem>
              <SelectItem value="SUSPENDED">SUSPENDED</SelectItem>
              <SelectItem value="ONBOARDING">ONBOARDING</SelectItem>
            </SelectContent>
          </Select>

          <div className="font-mono text-xs text-muted-foreground">
            {filteredMerchants.length} of {(merchantsQuery.data ?? []).length}{" "}
            tenants
          </div>
        </CardContent>
      </Card>

      {/* Table */}
      <Card>
        <CardHeader className="border-b border-border/60">
          <CardTitle className="flex items-center gap-2 text-base">
            <Building2 className="size-4 text-emerald-400" />
            Tenant Registry
          </CardTitle>
          <CardDescription>
            Every pricing or status mutation is atomically written to immutable
            audit logs.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-4">
          {merchantsQuery.isLoading ? (
            <div className="space-y-3" data-testid="merchants-loading">
              {Array.from({ length: 4 }).map((_, i) => (
                <Skeleton key={i} className="h-12 w-full rounded-lg" />
              ))}
            </div>
          ) : merchantsQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Failed to load merchants</AlertTitle>
              <AlertDescription>
                {merchantsQuery.error instanceof Error
                  ? merchantsQuery.error.message
                  : "Unable to query /v1/admin/merchants"}
              </AlertDescription>
            </Alert>
          ) : filteredMerchants.length === 0 ? (
            <div className="rounded-lg border border-dashed p-10 text-center text-sm text-muted-foreground">
              No merchants match your current filter.
            </div>
          ) : (
            <Table data-testid="merchants-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Merchant</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead>Currency</TableHead>
                  <TableHead>Fee Schedule</TableHead>
                  <TableHead>Auto-Failover</TableHead>
                  <TableHead>Updated</TableHead>
                  <TableHead className="text-right">Actions</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {filteredMerchants.map((merchant) => {
                  const statusStyle = getMerchantStatusStyle(merchant.status);
                  return (
                    <TableRow
                      key={merchant.id}
                      data-testid={`merchant-row-${merchant.slug}`}
                    >
                      <TableCell>
                        <div className="font-medium text-foreground">
                          {merchant.name}
                        </div>
                        <div className="font-mono text-xs text-muted-foreground">
                          {merchant.slug} • {merchant.id.slice(0, 8)}…
                        </div>
                      </TableCell>
                      <TableCell>
                        <Badge
                          variant="outline"
                          className={cn(
                            "gap-1.5 font-mono text-[11px]",
                            statusStyle.badgeClass
                          )}
                        >
                          <span
                            className={cn(
                              "size-1.5 rounded-full",
                              statusStyle.dotClass
                            )}
                          />
                          {statusStyle.label}
                        </Badge>
                      </TableCell>
                      <TableCell className="font-mono font-semibold">
                        {merchant.default_currency}
                      </TableCell>
                      <TableCell className="font-mono text-xs">
                        <span>{merchant.fee_bps} bps</span>
                        <span className="text-muted-foreground"> + </span>
                        <MoneyDisplay
                          amountMinor={merchant.fee_fixed_minor}
                          currency={merchant.default_currency}
                        />
                      </TableCell>
                      <TableCell>
                        <Badge
                          variant={
                            merchant.auto_failover_enabled
                              ? "secondary"
                              : "outline"
                          }
                          className="font-mono text-[11px]"
                        >
                          {merchant.auto_failover_enabled
                            ? "ENABLED"
                            : "DISABLED"}
                        </Badge>
                      </TableCell>
                      <TableCell className="font-mono text-xs text-muted-foreground">
                        {formatTimestamp(merchant.updated_at)}
                      </TableCell>
                      <TableCell className="text-right">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={!canWrite}
                          onClick={() => openEditDrawer(merchant)}
                          data-testid={`edit-merchant-btn-${merchant.slug}`}
                        >
                          <Pencil className="size-3.5" />
                          <span>Edit</span>
                        </Button>
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Create Merchant Modal */}
      <Dialog open={createOpen} onOpenChange={setCreateOpen}>
        <DialogContent
          className="sm:max-w-lg"
          data-testid="create-merchant-dialog"
        >
          <DialogHeader>
            <DialogTitle>Provision New Merchant</DialogTitle>
            <DialogDescription>
              Creates the merchant record, provisions default double-entry
              ledger accounts, and creates an initial MERCHANT_OWNER user.
            </DialogDescription>
          </DialogHeader>

          <form onSubmit={handleCreateSubmit} className="space-y-4">
            {createError && (
              <Alert variant="destructive">
                <AlertTriangle className="size-4" />
                <AlertDescription>{createError}</AlertDescription>
              </Alert>
            )}

            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label htmlFor="create-merchant-name">Merchant Name</Label>
                <Input
                  id="create-merchant-name"
                  required
                  value={createForm.name}
                  onChange={(e) => {
                    const nextName = e.target.value;
                    setCreateForm((prev) => ({
                      ...prev,
                      name: nextName,
                      slug: prev.slugTouched
                        ? prev.slug
                        : slugifyMerchantName(nextName),
                    }));
                  }}
                  placeholder="Acme Global Commerce"
                  data-testid="create-merchant-name"
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="create-merchant-slug">URL Slug</Label>
                <Input
                  id="create-merchant-slug"
                  required
                  value={createForm.slug}
                  onChange={(e) =>
                    setCreateForm((prev) => ({
                      ...prev,
                      slug: e.target.value.toLowerCase(),
                      slugTouched: true,
                    }))
                  }
                  placeholder="acme-global"
                  className="font-mono"
                  data-testid="create-merchant-slug"
                />
              </div>
            </div>

            <div className="grid gap-3 sm:grid-cols-3">
              <div className="space-y-1.5">
                <Label htmlFor="create-merchant-currency">
                  Default Currency
                </Label>
                <Select
                  value={createForm.default_currency}
                  onValueChange={(v) =>
                    setCreateForm((prev) => ({
                      ...prev,
                      default_currency: v as SupportedCurrency,
                    }))
                  }
                >
                  <SelectTrigger
                    id="create-merchant-currency"
                    className="w-full"
                    data-testid="create-merchant-currency"
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {CURRENCIES.map((ccy) => (
                      <SelectItem key={ccy} value={ccy}>
                        {ccy}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="create-merchant-fee-bps">Fee (bps)</Label>
                <Input
                  id="create-merchant-fee-bps"
                  type="number"
                  min={0}
                  step={1}
                  required
                  value={createForm.fee_bps}
                  onChange={(e) =>
                    setCreateForm((prev) => ({
                      ...prev,
                      fee_bps: e.target.value,
                    }))
                  }
                  className="font-mono"
                  data-testid="create-merchant-fee-bps"
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="create-merchant-fee-fixed">
                  Fixed Fee (minor)
                </Label>
                <Input
                  id="create-merchant-fee-fixed"
                  type="number"
                  min={0}
                  step={1}
                  required
                  value={createForm.fee_fixed_minor}
                  onChange={(e) =>
                    setCreateForm((prev) => ({
                      ...prev,
                      fee_fixed_minor: e.target.value,
                    }))
                  }
                  className="font-mono"
                  data-testid="create-merchant-fee-fixed"
                />
                {createFixedPreview !== null && (
                  <p className="font-mono text-[11px] text-muted-foreground">
                    Preview:{" "}
                    <MoneyDisplay
                      amountMinor={createFixedPreview}
                      currency={createForm.default_currency}
                    />
                  </p>
                )}
              </div>
            </div>

            <div className="flex items-center justify-between rounded-lg border border-border/70 bg-muted/30 px-3 py-2.5">
              <div>
                <Label
                  htmlFor="create-merchant-failover"
                  className="text-sm font-medium"
                >
                  Cascading PoP Auto-Failover
                </Label>
                <p className="text-xs text-muted-foreground">
                  Automatically retry soft declines across backup PoPs
                </p>
              </div>
              <Switch
                id="create-merchant-failover"
                checked={createForm.auto_failover_enabled}
                onCheckedChange={(checked) =>
                  setCreateForm((prev) => ({
                    ...prev,
                    auto_failover_enabled: checked,
                  }))
                }
              />
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label htmlFor="create-owner-email">Owner Email</Label>
                <Input
                  id="create-owner-email"
                  type="email"
                  required
                  value={createForm.owner_email}
                  onChange={(e) =>
                    setCreateForm((prev) => ({
                      ...prev,
                      owner_email: e.target.value,
                    }))
                  }
                  placeholder="owner@merchant.local"
                  data-testid="create-owner-email"
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="create-owner-password">Owner Password</Label>
                <Input
                  id="create-owner-password"
                  type="password"
                  minLength={8}
                  required
                  value={createForm.owner_password}
                  onChange={(e) =>
                    setCreateForm((prev) => ({
                      ...prev,
                      owner_password: e.target.value,
                    }))
                  }
                  placeholder="Min 8 characters"
                  data-testid="create-owner-password"
                />
              </div>
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => setCreateOpen(false)}
                disabled={createMutation.isPending}
              >
                Cancel
              </Button>
              <Button
                type="submit"
                disabled={createMutation.isPending}
                data-testid="create-merchant-submit-btn"
              >
                {createMutation.isPending
                  ? "Provisioning..."
                  : "Provision Merchant"}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* Edit Merchant Pricing & Status Drawer */}
      <Sheet
        open={editingMerchant !== null}
        onOpenChange={(open) => {
          if (!open) setEditingMerchant(null);
        }}
      >
        <SheetContent
          side="right"
          className="sm:max-w-md overflow-y-auto"
          data-testid="edit-merchant-sheet"
        >
          <SheetHeader className="border-b border-border/60">
            <SheetTitle>Edit Pricing &amp; Status</SheetTitle>
            <SheetDescription>
              {editingMerchant
                ? `${editingMerchant.name} (${editingMerchant.slug})`
                : ""}
            </SheetDescription>
          </SheetHeader>

          {editingMerchant && (
            <form
              onSubmit={handleEditSubmit}
              className="flex flex-1 flex-col gap-5 p-4"
            >
              {editError && (
                <Alert variant="destructive">
                  <AlertTriangle className="size-4" />
                  <AlertDescription>{editError}</AlertDescription>
                </Alert>
              )}

              <div className="space-y-2">
                <Label htmlFor="edit-merchant-status">Lifecycle Status</Label>
                <Select
                  value={editForm.status}
                  onValueChange={(v) =>
                    setEditForm((prev) => ({
                      ...prev,
                      status: v as MerchantSettings["status"],
                    }))
                  }
                >
                  <SelectTrigger
                    id="edit-merchant-status"
                    className="w-full"
                    data-testid="edit-merchant-status-select"
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="ACTIVE">ACTIVE</SelectItem>
                    <SelectItem value="ONBOARDING">ONBOARDING</SelectItem>
                    <SelectItem value="SUSPENDED">SUSPENDED</SelectItem>
                  </SelectContent>
                </Select>
                {editForm.status === "SUSPENDED" && (
                  <div className="flex items-start gap-2 rounded-lg border border-rose-500/35 bg-rose-500/10 p-2.5 text-xs text-rose-400">
                    <ShieldAlert className="mt-0.5 size-4 shrink-0" />
                    <span>
                      Suspending immediately rejects all API key requests with
                      403 MERCHANT_SUSPENDED.
                    </span>
                  </div>
                )}
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="edit-merchant-fee-bps">
                    Variable Fee (bps)
                  </Label>
                  <Input
                    id="edit-merchant-fee-bps"
                    type="number"
                    min={0}
                    step={1}
                    required
                    value={editForm.fee_bps}
                    onChange={(e) =>
                      setEditForm((prev) => ({
                        ...prev,
                        fee_bps: e.target.value,
                      }))
                    }
                    className="font-mono"
                    data-testid="edit-merchant-fee-bps"
                  />
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="edit-merchant-fee-fixed">
                    Fixed Fee (minor units)
                  </Label>
                  <Input
                    id="edit-merchant-fee-fixed"
                    type="number"
                    min={0}
                    step={1}
                    required
                    value={editForm.fee_fixed_minor}
                    onChange={(e) =>
                      setEditForm((prev) => ({
                        ...prev,
                        fee_fixed_minor: e.target.value,
                      }))
                    }
                    className="font-mono"
                    data-testid="edit-merchant-fee-fixed"
                  />
                  {editFixedPreview !== null && (
                    <p className="font-mono text-[11px] text-muted-foreground">
                      Preview:{" "}
                      <MoneyDisplay
                        amountMinor={editFixedPreview}
                        currency={editingMerchant.default_currency}
                      />
                    </p>
                  )}
                </div>
              </div>

              <div className="flex items-center justify-between rounded-lg border border-border/70 bg-muted/30 px-3 py-2.5">
                <div>
                  <Label htmlFor="edit-merchant-failover">
                    Auto-Failover Routing
                  </Label>
                  <p className="text-xs text-muted-foreground">
                    Cascade soft declines to backup PoP
                  </p>
                </div>
                <Switch
                  id="edit-merchant-failover"
                  checked={editForm.auto_failover_enabled}
                  onCheckedChange={(checked) =>
                    setEditForm((prev) => ({
                      ...prev,
                      auto_failover_enabled: checked,
                    }))
                  }
                />
              </div>

              <SheetFooter className="border-t border-border/60 px-0 pt-4">
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setEditingMerchant(null)}
                  disabled={updateMutation.isPending}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  variant={
                    editForm.status === "SUSPENDED" ? "destructive" : "default"
                  }
                  disabled={updateMutation.isPending}
                  data-testid="edit-merchant-save-btn"
                >
                  {updateMutation.isPending
                    ? "Saving..."
                    : editForm.status === "SUSPENDED" &&
                        editingMerchant.status !== "SUSPENDED"
                      ? "Suspend Merchant..."
                      : "Save Changes"}
                </Button>
              </SheetFooter>
            </form>
          )}
        </SheetContent>
      </Sheet>

      {/* Explicit Confirmation Guardrail for Merchant Suspension */}
      <ConfirmActionDialog
        open={pendingSuspendPayload !== null}
        onOpenChange={(open) => {
          if (!open) setPendingSuspendPayload(null);
        }}
        title={
          pendingSuspendPayload
            ? `Suspend ${pendingSuspendPayload.merchant.name}?`
            : "Suspend Merchant?"
        }
        description="You are about to transition this merchant account to SUSPENDED status."
        impactSummary="All live & sandbox API key mutations for this merchant will immediately return HTTP 403 (MERCHANT_SUSPENDED), and hosted checkouts will be blocked. This event is permanently logged in the audit trail."
        confirmLabel="Confirm Suspension"
        variant="destructive"
        isPending={updateMutation.isPending}
        testId="confirm-suspend-merchant-dialog"
        onConfirm={() => {
          if (!pendingSuspendPayload) return;
          updateMutation.mutate({
            id: pendingSuspendPayload.merchant.id,
            payload: pendingSuspendPayload.payload,
          });
        }}
      />
    </div>
  );
}
