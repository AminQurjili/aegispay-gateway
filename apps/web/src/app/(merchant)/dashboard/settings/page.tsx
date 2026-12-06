"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Building2,
  Percent,
  Shuffle,
} from "lucide-react";
import { toast } from "sonner";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { MoneyDisplay } from "@/components/money/money-display";
import {
  fetchPortalSettings,
  formatBpsAsPercentage,
  formatTimestamp,
  portalQueryKeys,
  updatePortalSettings,
} from "@/components/merchant/portal-api";
import { ApiError } from "@/lib/api-client";

export default function MerchantSettingsPage() {
  const queryClient = useQueryClient();

  const settingsQuery = useQuery({
    queryKey: portalQueryKeys.settings,
    queryFn: fetchPortalSettings,
  });

  const updateMutation = useMutation({
    mutationFn: (auto_failover_enabled: boolean) =>
      updatePortalSettings({ auto_failover_enabled }),
    onSuccess: (updated) => {
      queryClient.setQueryData(portalQueryKeys.settings, updated);
      toast.success(
        updated.auto_failover_enabled
          ? "Automatic soft-decline failover enabled"
          : "Automatic soft-decline failover disabled"
      );
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError
          ? err.message
          : "Failed to update routing preference"
      );
    },
  });

  if (settingsQuery.isLoading) {
    return (
      <div className="space-y-6">
        <Skeleton className="h-8 w-52" />
        <Skeleton className="h-48 w-full rounded-xl" />
        <Skeleton className="h-36 w-full rounded-xl" />
        <Skeleton className="h-36 w-full rounded-xl" />
      </div>
    );
  }

  if (settingsQuery.isError || !settingsQuery.data) {
    return (
      <Alert variant="destructive">
        <AlertTriangle className="size-4" />
        <AlertTitle>Unable to load merchant settings</AlertTitle>
        <AlertDescription>
          {settingsQuery.error instanceof Error
            ? settingsQuery.error.message
            : "Could not query /v1/portal/settings."}
        </AlertDescription>
      </Alert>
    );
  }

  const settings = settingsQuery.data;

  return (
    <div className="space-y-6">
      <div>
        <h1 className="font-heading text-2xl font-semibold tracking-tight">
          Merchant Settings
        </h1>
        <p className="text-sm text-muted-foreground">
          Review your tenant profile, commercial fee schedule, and PoP routing
          failover preference.
        </p>
      </div>

      {/* Merchant Profile */}
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <Building2 className="size-4 text-primary" />
            <span>Merchant Profile</span>
          </CardTitle>
          <CardDescription>
            Core tenant identity and settlement currency configuration
          </CardDescription>
        </CardHeader>
        <CardContent>
          <dl className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
            <div>
              <dt className="text-xs text-muted-foreground">Display Name</dt>
              <dd className="mt-1 text-sm font-medium">{settings.name}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted-foreground">Merchant Slug</dt>
              <dd className="mt-1 font-mono text-sm">{settings.slug}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted-foreground">Account Status</dt>
              <dd className="mt-1">
                <Badge
                  variant="outline"
                  className={
                    settings.status === "ACTIVE"
                      ? "border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400"
                      : "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400"
                  }
                >
                  {settings.status}
                </Badge>
              </dd>
            </div>
            <div>
              <dt className="text-xs text-muted-foreground">Merchant ID</dt>
              <dd className="mt-1 font-mono text-xs text-muted-foreground">
                {settings.id}
              </dd>
            </div>
            <div>
              <dt className="text-xs text-muted-foreground">
                Default Settlement Currency
              </dt>
              <dd className="mt-1 font-mono text-sm font-semibold">
                {settings.default_currency}
              </dd>
            </div>
            <div>
              <dt className="text-xs text-muted-foreground">Onboarded At</dt>
              <dd className="mt-1 font-mono text-xs text-muted-foreground">
                {formatTimestamp(settings.created_at)}
              </dd>
            </div>
          </dl>
        </CardContent>
      </Card>

      {/* Commercial Fee Schedule */}
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <Percent className="size-4 text-primary" />
            <span>Fee Schedule</span>
          </CardTitle>
          <CardDescription>
            Deterministic gateway fee deducted per captured payment intent
          </CardDescription>
        </CardHeader>
        <CardContent>
          <div className="grid gap-4 sm:grid-cols-2">
            <div className="rounded-lg border bg-muted/30 p-4">
              <p className="text-xs text-muted-foreground">
                Variable Processing Rate
              </p>
              <p className="mt-1 font-mono text-2xl font-semibold tabular-nums">
                {formatBpsAsPercentage(settings.fee_bps)}
              </p>
              <p className="mt-0.5 font-mono text-xs text-muted-foreground">
                {settings.fee_bps} basis points
              </p>
            </div>
            <div className="rounded-lg border bg-muted/30 p-4">
              <p className="text-xs text-muted-foreground">
                Fixed Per-Transaction Fee
              </p>
              <p className="mt-1 text-2xl font-semibold tracking-tight">
                <MoneyDisplay
                  amountMinor={settings.fee_fixed_minor}
                  currency={settings.default_currency}
                  includeCode
                />
              </p>
              <p className="mt-0.5 font-mono text-xs text-muted-foreground">
                {settings.fee_fixed_minor} minor units
              </p>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Routing & Failover Preference */}
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <Shuffle className="size-4 text-primary" />
            <span>Smart PoP Routing &amp; Failover</span>
          </CardTitle>
          <CardDescription>
            Control automatic cascading across upstream acquirer Points of
            Presence
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <Separator />
          <div className="flex items-center justify-between gap-4">
            <div className="space-y-1">
              <Label
                htmlFor="auto-failover-switch"
                className="text-sm font-medium"
              >
                Automatic Soft-Decline Failover
              </Label>
              <p className="text-xs text-muted-foreground">
                When enabled, soft declines (e.g.{" "}
                <code className="font-mono">IssuerUnavailable</code>) on{" "}
                <code className="font-mono">pop_sim_primary</code> automatically
                cascade to <code className="font-mono">pop_sim_backup</code>{" "}
                within the same authorization request.
              </p>
            </div>

            <Switch
              id="auto-failover-switch"
              data-testid="auto-failover-switch"
              checked={settings.auto_failover_enabled}
              disabled={updateMutation.isPending}
              onCheckedChange={(checked) => updateMutation.mutate(checked)}
            />
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
