"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Check,
  Copy,
  Loader2,
  Plus,
  RefreshCw,
  RotateCw,
  ShieldAlert,
  Webhook,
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
import {
  createPortalWebhookEndpoint,
  fetchPortalWebhookDeliveries,
  fetchPortalWebhookEndpoints,
  formatTimestamp,
  portalQueryKeys,
  replayPortalWebhookDelivery,
  togglePortalWebhookEndpoint,
  WEBHOOK_EVENT_OPTIONS,
} from "@/components/merchant/portal-api";
import { ApiError } from "@/lib/api-client";
import type { CreatedWebhookEndpointResponse } from "@/lib/types";

export default function MerchantWebhooksPage() {
  const queryClient = useQueryClient();

  const [addOpen, setAddOpen] = useState(false);
  const [urlInput, setUrlInput] = useState("");
  const [selectedEvents, setSelectedEvents] = useState<string[]>(["*"]);
  const [createError, setCreateError] = useState<string | null>(null);
  const [createdSecret, setCreatedSecret] =
    useState<CreatedWebhookEndpointResponse | null>(null);
  const [copiedSecret, setCopiedSecret] = useState(false);
  const [replayingId, setReplayingId] = useState<string | null>(null);

  const endpointsQuery = useQuery({
    queryKey: portalQueryKeys.webhookEndpoints,
    queryFn: fetchPortalWebhookEndpoints,
  });

  const deliveriesQuery = useQuery({
    queryKey: portalQueryKeys.webhookDeliveries,
    queryFn: fetchPortalWebhookDeliveries,
  });

  const createMutation = useMutation({
    mutationFn: (payload: { url: string; enabled_events: string[] }) =>
      createPortalWebhookEndpoint(payload),
    onSuccess: (res) => {
      setCreatedSecret(res);
      setCreateError(null);
      setUrlInput("");
      setSelectedEvents(["*"]);
      void queryClient.invalidateQueries({
        queryKey: portalQueryKeys.webhookEndpoints,
      });
      toast.success("Webhook endpoint registered");
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError
          ? err.message
          : "Failed to register webhook endpoint";
      setCreateError(msg);
      toast.error(msg);
    },
  });

  const toggleMutation = useMutation({
    mutationFn: ({ id, is_active }: { id: string; is_active: boolean }) =>
      togglePortalWebhookEndpoint(id, is_active),
    onSuccess: (updated) => {
      void queryClient.invalidateQueries({
        queryKey: portalQueryKeys.webhookEndpoints,
      });
      toast.success(
        updated.is_active
          ? "Webhook endpoint enabled"
          : "Webhook endpoint paused"
      );
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError
          ? err.message
          : "Failed to update webhook status"
      );
    },
  });

  const replayMutation = useMutation({
    mutationFn: (deliveryId: string) => {
      setReplayingId(deliveryId);
      return replayPortalWebhookDelivery(deliveryId);
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({
        queryKey: portalQueryKeys.webhookDeliveries,
      });
      toast.success("Webhook delivery requeued for immediate dispatch");
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError ? err.message : "Failed to replay delivery"
      );
    },
    onSettled: () => {
      setReplayingId(null);
    },
  });

  function handleAddOpenChange(nextOpen: boolean) {
    if (!nextOpen) {
      // Purge show-once signing_secret when modal closes
      setCreatedSecret(null);
      setCopiedSecret(false);
      setCreateError(null);
    }
    setAddOpen(nextOpen);
  }

  function toggleEventSelection(eventValue: string) {
    if (eventValue === "*") {
      setSelectedEvents(["*"]);
      return;
    }
    setSelectedEvents((prev) => {
      const withoutWildcard = prev.filter((item) => item !== "*");
      if (withoutWildcard.includes(eventValue)) {
        const next = withoutWildcard.filter((item) => item !== eventValue);
        return next.length === 0 ? ["*"] : next;
      }
      return [...withoutWildcard, eventValue];
    });
  }

  function handleCreateSubmit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    setCreateError(null);
    const trimmed = urlInput.trim();
    if (!trimmed) {
      setCreateError("Destination URL is required.");
      return;
    }
    createMutation.mutate({
      url: trimmed,
      enabled_events: selectedEvents.length > 0 ? selectedEvents : ["*"],
    });
  }

  async function handleCopySigningSecret() {
    if (!createdSecret) return;
    try {
      await navigator.clipboard.writeText(createdSecret.signing_secret);
      setCopiedSecret(true);
      toast.success("Signing secret copied to clipboard");
      setTimeout(() => setCopiedSecret(false), 2000);
    } catch {
      toast.error("Unable to copy signing secret");
    }
  }

  const endpoints = endpointsQuery.data ?? [];
  const deliveries = deliveriesQuery.data ?? [];

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">
            Webhooks &amp; Delivery Logs
          </h1>
          <p className="text-sm text-muted-foreground">
            Receive HMAC-SHA256 signed notifications (
            <code className="font-mono">X-Aegis-Signature</code>) and replay
            failed deliveries in one click.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => {
              void endpointsQuery.refetch();
              void deliveriesQuery.refetch();
            }}
            disabled={endpointsQuery.isFetching || deliveriesQuery.isFetching}
          >
            <RefreshCw
              className={`size-3.5 ${
                endpointsQuery.isFetching || deliveriesQuery.isFetching
                  ? "animate-spin"
                  : ""
              }`}
            />
            <span>Refresh</span>
          </Button>
          <Button
            type="button"
            onClick={() => handleAddOpenChange(true)}
            data-testid="add-webhook-endpoint-btn"
          >
            <Plus className="size-4" />
            <span>Add Endpoint</span>
          </Button>
        </div>
      </div>

      {/* Configured Endpoints */}
      <Card>
        <CardHeader>
          <CardTitle>Configured Endpoints</CardTitle>
          <CardDescription>
            Subscribed callback URLs and active delivery switches
          </CardDescription>
        </CardHeader>
        <CardContent>
          {endpointsQuery.isLoading ? (
            <div className="space-y-2">
              {Array.from({ length: 3 }).map((_, idx) => (
                <Skeleton key={idx} className="h-14 w-full" />
              ))}
            </div>
          ) : endpointsQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Unable to load webhook endpoints</AlertTitle>
              <AlertDescription>
                {endpointsQuery.error instanceof Error
                  ? endpointsQuery.error.message
                  : "Failed to query /v1/portal/webhooks/endpoints."}
              </AlertDescription>
            </Alert>
          ) : endpoints.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed py-10 text-center">
              <Webhook className="size-8 text-muted-foreground" />
              <p className="text-sm font-medium">No webhook endpoints added</p>
              <p className="text-xs text-muted-foreground">
                Add an HTTP/HTTPS endpoint to receive real-time payment and
                refund lifecycle events.
              </p>
            </div>
          ) : (
            <Table data-testid="webhook-endpoints-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Endpoint URL</TableHead>
                  <TableHead>Subscribed Events</TableHead>
                  <TableHead>Signing Secret</TableHead>
                  <TableHead>Active</TableHead>
                  <TableHead className="text-right">Created</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {endpoints.map((ep) => (
                  <TableRow key={ep.id} data-testid={`webhook-endpoint-${ep.id}`}>
                    <TableCell className="max-w-72 truncate font-mono text-xs font-medium">
                      {ep.url}
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap gap-1">
                        {ep.enabled_events.map((evt) => (
                          <Badge
                            key={evt}
                            variant="secondary"
                            className="font-mono text-[10px]"
                          >
                            {evt}
                          </Badge>
                        ))}
                      </div>
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {ep.signing_secret_prefix}
                    </TableCell>
                    <TableCell>
                      <Switch
                        checked={ep.is_active}
                        disabled={toggleMutation.isPending}
                        aria-label={`Toggle webhook ${ep.url}`}
                        onCheckedChange={(checked) =>
                          toggleMutation.mutate({
                            id: ep.id,
                            is_active: checked,
                          })
                        }
                      />
                    </TableCell>
                    <TableCell className="text-right font-mono text-xs text-muted-foreground">
                      {formatTimestamp(ep.created_at)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Delivery Logs Table */}
      <Card>
        <CardHeader>
          <CardTitle>Delivery Log</CardTitle>
          <CardDescription>
            Recent webhook dispatch attempts with HTTP response diagnostics and
            1-click replay
          </CardDescription>
        </CardHeader>
        <CardContent>
          {deliveriesQuery.isLoading ? (
            <div className="space-y-2">
              {Array.from({ length: 5 }).map((_, idx) => (
                <Skeleton key={idx} className="h-12 w-full" />
              ))}
            </div>
          ) : deliveriesQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Unable to load delivery logs</AlertTitle>
              <AlertDescription>
                {deliveriesQuery.error instanceof Error
                  ? deliveriesQuery.error.message
                  : "Failed to query /v1/portal/webhooks/deliveries."}
              </AlertDescription>
            </Alert>
          ) : deliveries.length === 0 ? (
            <div className="rounded-lg border border-dashed py-10 text-center text-sm text-muted-foreground">
              No webhook deliveries dispatched yet.
            </div>
          ) : (
            <Table data-testid="webhook-deliveries-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Status</TableHead>
                  <TableHead>HTTP</TableHead>
                  <TableHead>Attempt</TableHead>
                  <TableHead>Latency</TableHead>
                  <TableHead>Response / Error Excerpt</TableHead>
                  <TableHead>Dispatched At</TableHead>
                  <TableHead className="text-right">Action</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {deliveries.map((deliv) => (
                  <TableRow
                    key={deliv.id}
                    data-testid={`webhook-delivery-row-${deliv.id}`}
                  >
                    <TableCell>
                      {deliv.succeeded ? (
                        <Badge
                          variant="outline"
                          className="border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400"
                        >
                          Succeeded
                        </Badge>
                      ) : (
                        <Badge
                          variant="outline"
                          className="border-rose-500/30 bg-rose-500/12 text-rose-700 dark:text-rose-400"
                        >
                          Failed
                        </Badge>
                      )}
                    </TableCell>
                    <TableCell className="font-mono text-xs tabular-nums">
                      {deliv.http_status ?? "ERR"}
                    </TableCell>
                    <TableCell className="font-mono text-xs tabular-nums">
                      #{deliv.attempt_number}
                    </TableCell>
                    <TableCell className="font-mono text-xs tabular-nums text-muted-foreground">
                      {deliv.latency_ms !== null
                        ? `${deliv.latency_ms}ms`
                        : "—"}
                    </TableCell>
                    <TableCell className="max-w-72 truncate font-mono text-xs text-muted-foreground">
                      {deliv.error_message ||
                        deliv.response_body_excerpt ||
                        "—"}
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {formatTimestamp(deliv.created_at)}
                    </TableCell>
                    <TableCell className="text-right">
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        onClick={() => replayMutation.mutate(deliv.id)}
                        disabled={
                          replayMutation.isPending && replayingId === deliv.id
                        }
                        data-testid={`replay-webhook-btn-${deliv.id}`}
                      >
                        {replayMutation.isPending && replayingId === deliv.id ? (
                          <Loader2 className="size-3 animate-spin" />
                        ) : (
                          <RotateCw className="size-3" />
                        )}
                        <span>Replay</span>
                      </Button>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Add Webhook Endpoint & Show-Once Signing Secret Modal */}
      <Dialog open={addOpen} onOpenChange={handleAddOpenChange}>
        <DialogContent className="sm:max-w-lg" data-testid="add-webhook-dialog">
          <DialogHeader>
            <DialogTitle>
              {createdSecret
                ? "Save Webhook Signing Secret"
                : "Add Webhook Endpoint"}
            </DialogTitle>
            <DialogDescription>
              {createdSecret
                ? "Use this secret to verify X-Aegis-Signature HMAC-SHA256 headers."
                : "Configure an HTTP/HTTPS endpoint URL and select subscribed events."}
            </DialogDescription>
          </DialogHeader>

          {createdSecret ? (
            <div className="space-y-4">
              <Alert className="border-amber-500/30 bg-amber-500/10">
                <ShieldAlert className="size-4 text-amber-500" />
                <AlertTitle>Shown Once</AlertTitle>
                <AlertDescription>
                  Store this <code className="font-mono">whsec_...</code>{" "}
                  signing secret securely. For security, only its masked prefix
                  is shown after you close this modal.
                </AlertDescription>
              </Alert>

              <div
                className="flex items-center justify-between gap-2 rounded-lg border border-emerald-500/35 bg-emerald-500/8 p-3"
                data-testid="webhook-signing-secret-box"
              >
                <code className="font-mono text-xs break-all text-foreground select-all">
                  {createdSecret.signing_secret}
                </code>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={handleCopySigningSecret}
                >
                  {copiedSecret ? (
                    <Check className="size-3.5 text-emerald-500" />
                  ) : (
                    <Copy className="size-3.5" />
                  )}
                  <span>{copiedSecret ? "Copied" : "Copy"}</span>
                </Button>
              </div>

              <DialogFooter>
                <Button
                  type="button"
                  onClick={() => handleAddOpenChange(false)}
                >
                  Done
                </Button>
              </DialogFooter>
            </div>
          ) : (
            <form onSubmit={handleCreateSubmit} className="space-y-4">
              {createError && (
                <Alert variant="destructive">
                  <AlertDescription>{createError}</AlertDescription>
                </Alert>
              )}

              <div className="space-y-1.5">
                <Label htmlFor="webhook-url-input">Endpoint URL</Label>
                <Input
                  id="webhook-url-input"
                  data-testid="webhook-url-input"
                  type="url"
                  value={urlInput}
                  onChange={(e) => setUrlInput(e.target.value)}
                  placeholder="https://api.merchant.example/webhooks/aegispay"
                  required
                  disabled={createMutation.isPending}
                />
              </div>

              <div className="space-y-2">
                <Label>Subscribed Events</Label>
                <div className="grid max-h-48 gap-2 overflow-y-auto rounded-lg border p-3">
                  {WEBHOOK_EVENT_OPTIONS.map((evt) => {
                    const checked = selectedEvents.includes(evt.value);
                    return (
                      <label
                        key={evt.value}
                        className="flex cursor-pointer items-center gap-2.5 text-xs"
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleEventSelection(evt.value)}
                          className="size-3.5 accent-primary"
                        />
                        <span className="font-mono">{evt.label}</span>
                      </label>
                    );
                  })}
                </div>
              </div>

              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => handleAddOpenChange(false)}
                  disabled={createMutation.isPending}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  disabled={createMutation.isPending}
                  data-testid="submit-create-webhook-btn"
                >
                  {createMutation.isPending && (
                    <Loader2 className="size-4 animate-spin" />
                  )}
                  <span>Create Endpoint</span>
                </Button>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
