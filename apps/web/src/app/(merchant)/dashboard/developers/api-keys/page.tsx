"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Check,
  Copy,
  KeyRound,
  Loader2,
  Plus,
  ShieldAlert,
  Trash2,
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
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  createPortalApiKey,
  fetchPortalApiKeys,
  formatTimestamp,
  portalQueryKeys,
  revokePortalApiKey,
} from "@/components/merchant/portal-api";
import { ApiError } from "@/lib/api-client";
import type { ApiKeySummary, CreatedApiKeyResponse } from "@/lib/types";

export default function MerchantApiKeysPage() {
  const queryClient = useQueryClient();

  const [createOpen, setCreateOpen] = useState(false);
  const [keyName, setKeyName] = useState("");
  const [createError, setCreateError] = useState<string | null>(null);
  const [createdSecret, setCreatedSecret] =
    useState<CreatedApiKeyResponse | null>(null);
  const [copiedSecret, setCopiedSecret] = useState(false);

  const [revokeTarget, setRevokeTarget] = useState<ApiKeySummary | null>(null);

  const keysQuery = useQuery({
    queryKey: portalQueryKeys.apiKeys,
    queryFn: fetchPortalApiKeys,
  });

  const createMutation = useMutation({
    mutationFn: (name: string) => createPortalApiKey({ name }),
    onSuccess: (res) => {
      setCreatedSecret(res);
      setCreateError(null);
      setKeyName("");
      void queryClient.invalidateQueries({ queryKey: portalQueryKeys.apiKeys });
      toast.success("Secret API key generated");
    },
    onError: (err) => {
      const msg =
        err instanceof ApiError ? err.message : "Failed to create API key";
      setCreateError(msg);
      toast.error(msg);
    },
  });

  const revokeMutation = useMutation({
    mutationFn: (id: string) => revokePortalApiKey(id),
    onSuccess: () => {
      setRevokeTarget(null);
      void queryClient.invalidateQueries({ queryKey: portalQueryKeys.apiKeys });
      toast.success("API key revoked");
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiError ? err.message : "Failed to revoke API key"
      );
    },
  });

  function handleCreateOpenChange(nextOpen: boolean) {
    if (!nextOpen) {
      // Security requirement: purge show-once plaintext_secret immediately on close
      setCreatedSecret(null);
      setCopiedSecret(false);
      setCreateError(null);
      setKeyName("");
    }
    setCreateOpen(nextOpen);
  }

  function handleCreateSubmit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const trimmed = keyName.trim();
    if (!trimmed) {
      setCreateError("Please enter a descriptive label for this API key.");
      return;
    }
    setCreateError(null);
    createMutation.mutate(trimmed);
  }

  async function handleCopySecret() {
    if (!createdSecret) return;
    try {
      await navigator.clipboard.writeText(createdSecret.plaintext_secret);
      setCopiedSecret(true);
      toast.success("Secret key copied to clipboard");
      setTimeout(() => setCopiedSecret(false), 2000);
    } catch {
      toast.error("Unable to copy secret key");
    }
  }

  const keys = keysQuery.data ?? [];

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="font-heading text-2xl font-semibold tracking-tight">
            API Keys
          </h1>
          <p className="text-sm text-muted-foreground">
            Manage bearer secret keys (<code className="font-mono">sk_test_...</code>)
            for server-to-server PaymentIntent &amp; Refund requests.
          </p>
        </div>
        <Button
          type="button"
          onClick={() => handleCreateOpenChange(true)}
          data-testid="create-api-key-btn"
        >
          <Plus className="size-4" />
          <span>Create Secret Key</span>
        </Button>
      </div>

      <Alert>
        <ShieldAlert className="size-4 text-amber-500" />
        <AlertTitle>Zero-Plaintext Storage Policy</AlertTitle>
        <AlertDescription>
          AegisPay hashes every API key with SHA-256 upon creation. The raw{" "}
          <code className="font-mono">sk_test_...</code> secret is displayed
          exactly once when generated and cannot be recovered afterward.
        </AlertDescription>
      </Alert>

      <Card>
        <CardHeader>
          <CardTitle>Issued Credentials</CardTitle>
          <CardDescription>
            Active and revoked secret keys scoped to your merchant account
          </CardDescription>
        </CardHeader>
        <CardContent>
          {keysQuery.isLoading ? (
            <div className="space-y-2">
              {Array.from({ length: 4 }).map((_, idx) => (
                <Skeleton key={idx} className="h-12 w-full" />
              ))}
            </div>
          ) : keysQuery.isError ? (
            <Alert variant="destructive">
              <AlertTriangle className="size-4" />
              <AlertTitle>Failed to load API keys</AlertTitle>
              <AlertDescription>
                {keysQuery.error instanceof Error
                  ? keysQuery.error.message
                  : "Could not query /v1/portal/api-keys."}
              </AlertDescription>
            </Alert>
          ) : keys.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed py-12 text-center">
              <KeyRound className="size-8 text-muted-foreground" />
              <p className="text-sm font-medium">No API keys created yet</p>
              <p className="text-xs text-muted-foreground">
                Create a secret key to authenticate backend API requests.
              </p>
            </div>
          ) : (
            <Table data-testid="api-keys-table">
              <TableHeader>
                <TableRow>
                  <TableHead>Name</TableHead>
                  <TableHead>Key Prefix</TableHead>
                  <TableHead>Scopes</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead>Created</TableHead>
                  <TableHead>Last Used</TableHead>
                  <TableHead className="text-right">Action</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {keys.map((keyItem) => {
                  const isRevoked = Boolean(keyItem.revoked_at);
                  return (
                    <TableRow key={keyItem.id} data-testid={`api-key-row-${keyItem.id}`}>
                      <TableCell className="font-medium">
                        {keyItem.name}
                      </TableCell>
                      <TableCell className="font-mono text-xs">
                        {keyItem.key_prefix}
                      </TableCell>
                      <TableCell>
                        <div className="flex flex-wrap gap-1">
                          {keyItem.scopes.map((scope) => (
                            <Badge
                              key={scope}
                              variant="secondary"
                              className="font-mono text-[10px]"
                            >
                              {scope}
                            </Badge>
                          ))}
                        </div>
                      </TableCell>
                      <TableCell>
                        {isRevoked ? (
                          <Badge
                            variant="outline"
                            className="border-rose-500/30 bg-rose-500/10 text-rose-700 dark:text-rose-400"
                          >
                            Revoked
                          </Badge>
                        ) : (
                          <Badge
                            variant="outline"
                            className="border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400"
                          >
                            Active
                          </Badge>
                        )}
                      </TableCell>
                      <TableCell className="font-mono text-xs text-muted-foreground">
                        {formatTimestamp(keyItem.created_at)}
                      </TableCell>
                      <TableCell className="font-mono text-xs text-muted-foreground">
                        {keyItem.last_used_at
                          ? formatTimestamp(keyItem.last_used_at)
                          : "Never used"}
                      </TableCell>
                      <TableCell className="text-right">
                        {!isRevoked && (
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            className="text-destructive hover:text-destructive"
                            onClick={() => setRevokeTarget(keyItem)}
                            data-testid={`revoke-api-key-${keyItem.id}`}
                          >
                            <Trash2 className="size-3.5" />
                            <span>Revoke</span>
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* Create Secret Key & Show-Once Modal */}
      <Dialog open={createOpen} onOpenChange={handleCreateOpenChange}>
        <DialogContent className="sm:max-w-lg" data-testid="create-api-key-dialog">
          <DialogHeader>
            <DialogTitle>
              {createdSecret
                ? "Save Your Secret Key Now"
                : "Create Secret API Key"}
            </DialogTitle>
            <DialogDescription>
              {createdSecret
                ? "This is the only time this secret key will be displayed."
                : "Assign a recognizable name to track where this key is deployed."}
            </DialogDescription>
          </DialogHeader>

          {createdSecret ? (
            <div className="space-y-4">
              <Alert className="border-amber-500/30 bg-amber-500/10">
                <ShieldAlert className="size-4 text-amber-500" />
                <AlertTitle>One-Time Secret Reveal</AlertTitle>
                <AlertDescription>
                  Copy and store this key in your secrets manager immediately.
                  Once you close this dialog, it cannot be retrieved again.
                </AlertDescription>
              </Alert>

              <div
                className="flex items-center justify-between gap-2 rounded-lg border border-emerald-500/35 bg-emerald-500/8 p-3"
                data-testid="api-key-plaintext-box"
              >
                <code className="font-mono text-xs break-all text-foreground select-all">
                  {createdSecret.plaintext_secret}
                </code>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={handleCopySecret}
                  data-testid="copy-api-key-secret-btn"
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
                  onClick={() => handleCreateOpenChange(false)}
                  data-testid="close-api-key-secret-btn"
                >
                  Done, I&apos;ve Saved This Key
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
                <Label htmlFor="api-key-name-input">Key Name</Label>
                <Input
                  id="api-key-name-input"
                  data-testid="api-key-name-input"
                  value={keyName}
                  onChange={(e) => setKeyName(e.target.value)}
                  placeholder="Checkout Backend Production"
                  maxLength={100}
                  required
                  disabled={createMutation.isPending}
                />
              </div>

              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => handleCreateOpenChange(false)}
                  disabled={createMutation.isPending}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  disabled={createMutation.isPending}
                  data-testid="submit-create-api-key-btn"
                >
                  {createMutation.isPending && (
                    <Loader2 className="size-4 animate-spin" />
                  )}
                  <span>Generate Secret Key</span>
                </Button>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>

      {/* Revoke Confirmation Dialog */}
      <Dialog
        open={Boolean(revokeTarget)}
        onOpenChange={(open) => {
          if (!open && !revokeMutation.isPending) {
            setRevokeTarget(null);
          }
        }}
      >
        <DialogContent className="sm:max-w-md" data-testid="revoke-api-key-dialog">
          <DialogHeader>
            <DialogTitle>Revoke Secret Key</DialogTitle>
            <DialogDescription>
              Any service authenticating with{" "}
              <span className="font-mono font-medium text-foreground">
                {revokeTarget?.key_prefix}
              </span>{" "}
              ({revokeTarget?.name}) will immediately receive HTTP 401
              Unauthorized.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => setRevokeTarget(null)}
              disabled={revokeMutation.isPending}
            >
              Cancel
            </Button>
            <Button
              type="button"
              variant="destructive"
              onClick={() => revokeTarget && revokeMutation.mutate(revokeTarget.id)}
              disabled={revokeMutation.isPending}
              data-testid="confirm-revoke-api-key-btn"
            >
              {revokeMutation.isPending && (
                <Loader2 className="size-4 animate-spin" />
              )}
              <span>Revoke Key Permanently</span>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
