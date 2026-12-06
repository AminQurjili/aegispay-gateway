"use client";

import { useEffect, useState, useSyncExternalStore } from "react";
import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTheme } from "next-themes";
import {
  AlertTriangle,
  BookOpenCheck,
  Building2,
  FileClock,
  LayoutDashboard,
  Lock,
  LogOut,
  Menu,
  Network,
  Scale,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import { toast } from "sonner";
import { ApiError, apiFetch } from "@/lib/api-client";
import {
  getCurrentUser,
  hasAdminRole,
  hasAdminWriteRole,
  logoutSession,
} from "@/lib/auth";
import type { AdminOverviewResponse } from "@/lib/types";
import { ThemeToggle } from "@/components/theme-toggle";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";
import { AdminContextProvider } from "@/components/admin/admin-context";

interface NavItem {
  href: string;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
  matchExact?: boolean;
  badgeKey?: "recon" | "cb";
}

const ADMIN_NAV_ITEMS: NavItem[] = [
  {
    href: "/admin",
    label: "Command Center",
    icon: LayoutDashboard,
    matchExact: true,
  },
  {
    href: "/admin/merchants",
    label: "Merchants",
    icon: Building2,
  },
  {
    href: "/admin/connectors",
    label: "PoP Connectors",
    icon: Network,
    badgeKey: "cb",
  },
  {
    href: "/admin/ledger",
    label: "Double-Entry Ledger",
    icon: BookOpenCheck,
  },
  {
    href: "/admin/recon",
    label: "Reconciliation",
    icon: Scale,
    badgeKey: "recon",
  },
  {
    href: "/admin/audit",
    label: "Audit Logs",
    icon: FileClock,
  },
];

const emptySubscribe = () => () => {};

function useIsMounted(): boolean {
  return useSyncExternalStore(
    emptySubscribe,
    () => true,
    () => false
  );
}

function AdminNavList({
  pathname,
  reconCount,
  openCbCount,
  onNavigate,
}: {
  pathname: string;
  reconCount: number;
  openCbCount: number;
  onNavigate?: () => void;
}) {
  return (
    <nav aria-label="Back Office Navigation" className="flex flex-col gap-1 px-2.5 py-3">
      {ADMIN_NAV_ITEMS.map((item) => {
        const isActive = item.matchExact
          ? pathname === item.href
          : pathname === item.href || pathname.startsWith(`${item.href}/`);
        const Icon = item.icon;
        const badgeCount =
          item.badgeKey === "recon"
            ? reconCount
            : item.badgeKey === "cb"
              ? openCbCount
              : 0;

        return (
          <Link
            key={item.href}
            href={item.href}
            onClick={onNavigate}
            aria-current={isActive ? "page" : undefined}
            className={cn(
              "group flex items-center justify-between rounded-lg px-3 py-2 text-sm font-medium transition-colors",
              isActive
                ? "bg-emerald-500/15 text-emerald-300 ring-1 ring-emerald-500/30"
                : "text-slate-400 hover:bg-slate-800/70 hover:text-slate-100"
            )}
          >
            <span className="flex items-center gap-2.5">
              <Icon
                className={cn(
                  "size-4 transition-colors",
                  isActive
                    ? "text-emerald-400"
                    : "text-slate-500 group-hover:text-slate-300"
                )}
              />
              <span>{item.label}</span>
            </span>
            {badgeCount > 0 && (
              <span
                className={cn(
                  "inline-flex min-w-5 items-center justify-center rounded-full px-1.5 py-0.5 font-mono text-[11px] font-semibold",
                  item.badgeKey === "recon"
                    ? "bg-orange-500/20 text-orange-300 ring-1 ring-orange-500/40"
                    : "bg-rose-500/20 text-rose-300 ring-1 ring-rose-500/40"
                )}
              >
                {badgeCount}
              </span>
            )}
          </Link>
        );
      })}
    </nav>
  );
}

export function AdminShell({ children }: { children: React.ReactNode }) {
  const pathname = usePathname();
  const router = useRouter();
  const queryClient = useQueryClient();
  const { theme } = useTheme();
  const mounted = useIsMounted();
  const [mobileOpen, setMobileOpen] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);

  const authQuery = useQuery({
    queryKey: ["auth", "me"],
    queryFn: getCurrentUser,
    retry: false,
    staleTime: 30_000,
  });

  const isUnauthenticated =
    authQuery.isError &&
    authQuery.error instanceof ApiError &&
    authQuery.error.status === 401;

  useEffect(() => {
    if (isUnauthenticated) {
      router.replace("/login");
    }
  }, [isUnauthenticated, router]);

  const user = authQuery.data;
  const authorized = Boolean(user && hasAdminRole(user));

  // Only poll overview metrics for nav badges once RBAC confirms admin role.
  const overviewQuery = useQuery({
    queryKey: ["admin", "overview"],
    queryFn: () => apiFetch<AdminOverviewResponse>("/v1/admin/overview"),
    enabled: authorized,
    refetchInterval: 30_000,
  });

  const forceObsidianDark = !mounted || theme !== "light";

  async function handleLogout() {
    setLoggingOut(true);
    try {
      await logoutSession();
      queryClient.clear();
      router.replace("/login");
    } catch {
      toast.error("Failed to end session cleanly");
    } finally {
      setLoggingOut(false);
    }
  }

  // Loading or redirecting on 401
  if (authQuery.isLoading || isUnauthenticated) {
    return (
      <div
        className="dark min-h-screen bg-[#090B10] text-slate-100"
        data-testid="admin-loading"
      >
        <div className="flex h-9 items-center justify-center border-b border-amber-500/30 bg-amber-950/60 px-4">
          <Skeleton className="h-3.5 w-72 bg-amber-500/20" />
        </div>
        <div className="mx-auto flex max-w-7xl flex-col gap-6 p-6">
          <div className="flex items-center justify-between">
            <Skeleton className="h-8 w-56 bg-slate-800" />
            <Skeleton className="h-8 w-36 bg-slate-800" />
          </div>
          <div className="grid gap-4 md:grid-cols-4">
            <Skeleton className="h-28 rounded-xl bg-slate-800/80" />
            <Skeleton className="h-28 rounded-xl bg-slate-800/80" />
            <Skeleton className="h-28 rounded-xl bg-slate-800/80" />
            <Skeleton className="h-28 rounded-xl bg-slate-800/80" />
          </div>
          <Skeleton className="h-72 rounded-xl bg-slate-800/60" />
        </div>
      </div>
    );
  }

  // Non-401 auth error (e.g. network down or 403 on /me)
  if (authQuery.isError && !isUnauthenticated) {
    const isForbiddenError =
      authQuery.error instanceof ApiError && authQuery.error.status === 403;
    return (
      <div
        className="dark flex min-h-screen items-center justify-center bg-[#090B10] p-6 text-slate-100"
        data-testid={isForbiddenError ? "admin-forbidden" : "admin-auth-error"}
      >
        <Card className="w-full max-w-md border-rose-500/30 bg-[#11151F] text-slate-100">
          <CardHeader>
            <div className="mb-2 flex size-11 items-center justify-center rounded-xl border border-rose-500/30 bg-rose-500/15 text-rose-400">
              <ShieldAlert className="size-5" />
            </div>
            <CardTitle className="text-lg">
              {isForbiddenError
                ? "403 Forbidden — Access Denied"
                : "Session Verification Failed"}
            </CardTitle>
            <CardDescription className="text-slate-400">
              {authQuery.error instanceof Error
                ? authQuery.error.message
                : "Unable to verify operator credentials."}
            </CardDescription>
          </CardHeader>
          <CardFooter className="flex justify-end gap-2 border-slate-800 bg-[#0D1018]">
            <Button variant="outline" onClick={() => authQuery.refetch()}>
              Retry
            </Button>
            <Button asChild>
              <Link href="/login">Go to Sign In</Link>
            </Button>
          </CardFooter>
        </Card>
      </div>
    );
  }

  // Authenticated non-admin user -> explicit 403 Forbidden screen, zero admin fetches
  if (!user || !hasAdminRole(user)) {
    return (
      <div
        className="dark flex min-h-screen flex-col bg-[#090B10] text-slate-100"
        data-testid="admin-forbidden"
      >
        <div className="flex h-9 items-center justify-center gap-2 border-b border-rose-500/35 bg-rose-950/60 px-4 font-mono text-[11px] font-semibold uppercase tracking-widest text-rose-200">
          <Lock className="size-3.5 text-rose-400" />
          <span>403 FORBIDDEN • PRIVILEGED OPERATIONS ZONE</span>
        </div>

        <div className="flex flex-1 items-center justify-center p-6">
          <Card className="w-full max-w-lg border-rose-500/30 bg-[#11151F] text-slate-100">
            <CardHeader>
              <div className="flex items-center justify-between">
                <Badge
                  variant="outline"
                  className="border-rose-500/40 bg-rose-500/15 font-mono text-rose-300"
                >
                  HTTP 403 FORBIDDEN
                </Badge>
                <span className="font-mono text-xs text-slate-400">
                  RBAC_GUARD
                </span>
              </div>
              <div className="mt-3 flex items-center gap-3">
                <div className="flex size-11 shrink-0 items-center justify-center rounded-xl border border-rose-500/30 bg-rose-500/15 text-rose-400">
                  <ShieldAlert className="size-6" />
                </div>
                <div>
                  <CardTitle className="text-xl text-white">
                    Internal Operations Access Required
                  </CardTitle>
                  <CardDescription className="text-slate-400">
                    Your account does not hold an internal Back Office role.
                  </CardDescription>
                </div>
              </div>
            </CardHeader>
            <CardContent className="space-y-3 text-sm text-slate-300">
              <div className="rounded-lg border border-slate-800 bg-[#090B10] p-3 font-mono text-xs">
                <div className="flex justify-between py-1">
                  <span className="text-slate-500">Signed-in Principal</span>
                  <span className="text-slate-200">{user?.email ?? "—"}</span>
                </div>
                <div className="flex justify-between py-1">
                  <span className="text-slate-500">Current Role</span>
                  <span className="text-amber-300">{user?.role ?? "NONE"}</span>
                </div>
                <div className="flex justify-between py-1">
                  <span className="text-slate-500">Required Roles</span>
                  <span className="text-emerald-400">
                    OPS_VIEWER | OPS_RISK | SUPER_ADMIN
                  </span>
                </div>
              </div>
              <p className="text-xs text-slate-400">
                Zero Back Office telemetry or ledger records were loaded. Please
                return to your Merchant Portal or sign in with an authorized
                operations account.
              </p>
            </CardContent>
            <CardFooter className="flex flex-wrap justify-between gap-2 border-slate-800 bg-[#0D1018]">
              <Button variant="outline" asChild>
                <Link href="/dashboard">Return to Merchant Portal</Link>
              </Button>
              <Button
                variant="destructive"
                onClick={handleLogout}
                disabled={loggingOut}
              >
                <LogOut className="size-4" />
                {loggingOut ? "Signing out..." : "Sign Out & Switch Account"}
              </Button>
            </CardFooter>
          </Card>
        </div>
      </div>
    );
  }

  const canWrite = hasAdminWriteRole(user);
  const reconCount = overviewQuery.data?.open_recon_count ?? 0;
  const openCbCount = overviewQuery.data?.open_circuit_breakers ?? 0;

  return (
    <AdminContextProvider value={{ user, canWrite }}>
      <div
        className={cn(
          forceObsidianDark && "dark",
          "flex min-h-screen flex-col bg-background text-foreground"
        )}
        data-testid="admin-shell"
      >
        {/* Top Privileged Session Amber/Obsidian Banner */}
        <header
          data-testid="admin-privileged-banner"
          className="sticky top-0 z-40 border-b border-amber-500/35 bg-gradient-to-r from-[#090B10] via-[#1B1408] to-[#090B10] text-amber-200"
        >
          <div className="flex h-9 items-center justify-between px-4">
            <div className="flex items-center gap-2 font-mono text-[11px] font-semibold tracking-wider uppercase">
              <span className="relative flex size-2" aria-hidden="true">
                <span className="absolute inline-flex size-full animate-ping rounded-full bg-amber-400 opacity-75" />
                <span className="relative inline-flex size-2 rounded-full bg-amber-400" />
              </span>
              <ShieldCheck className="size-3.5 text-amber-400" />
              <span>INTERNAL OPERATIONS • AUDIT LOGGING ACTIVE</span>
            </div>
            <div className="hidden items-center gap-3 font-mono text-[11px] sm:flex">
              <span className="text-amber-300/80">{user.email}</span>
              <Badge
                variant="outline"
                className="border-amber-500/40 bg-amber-500/15 font-mono text-[10px] text-amber-300"
              >
                {user.role}
              </Badge>
              {!canWrite && (
                <Badge
                  variant="outline"
                  className="border-slate-600 bg-slate-800/80 font-mono text-[10px] text-slate-300"
                >
                  READ-ONLY
                </Badge>
              )}
            </div>
          </div>
        </header>

        <div className="flex flex-1">
          {/* Desktop Obsidian Vault Sidebar */}
          <aside className="hidden w-64 shrink-0 flex-col border-r border-slate-800/90 bg-[#090B10] text-slate-100 lg:flex">
            <div className="flex h-14 items-center justify-between border-b border-slate-800/90 px-4">
              <Link href="/admin" className="flex items-center gap-2.5">
                <div className="flex size-8 items-center justify-center rounded-lg border border-emerald-500/35 bg-emerald-500/15 font-mono text-xs font-bold text-emerald-400">
                  Æ
                </div>
                <div>
                  <div className="text-sm font-semibold tracking-tight text-white">
                    AegisPay Ops
                  </div>
                  <div className="font-mono text-[10px] uppercase tracking-widest text-amber-400/90">
                    Obsidian Vault
                  </div>
                </div>
              </Link>
            </div>

            <div className="flex-1 overflow-y-auto">
              <AdminNavList
                pathname={pathname}
                reconCount={reconCount}
                openCbCount={openCbCount}
              />
            </div>

            <div className="border-t border-slate-800/90 p-3 space-y-2.5">
              {!canWrite && (
                <div className="flex items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-500/10 p-2 text-[11px] text-amber-300">
                  <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                  <span>
                    Viewer role active. Mutations require OPS_RISK or SUPER_ADMIN.
                  </span>
                </div>
              )}
              <div className="flex items-center justify-between rounded-lg border border-slate-800 bg-[#11151F] px-3 py-2">
                <div className="min-w-0">
                  <div className="truncate text-xs font-medium text-slate-200">
                    {user.email}
                  </div>
                  <div className="font-mono text-[10px] text-emerald-400">
                    {user.role}
                  </div>
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  onClick={handleLogout}
                  disabled={loggingOut}
                  aria-label="Sign out of Admin Console"
                  className="text-slate-400 hover:bg-slate-800 hover:text-rose-400"
                >
                  <LogOut className="size-4" />
                </Button>
              </div>
            </div>
          </aside>

          {/* Main Content Workspace */}
          <div className="flex min-w-0 flex-1 flex-col">
            {/* Top Utility Bar */}
            <div className="flex h-14 items-center justify-between border-b border-border/80 bg-[#0D1018] px-4 text-slate-100 lg:px-6">
              <div className="flex items-center gap-3">
                <Sheet open={mobileOpen} onOpenChange={setMobileOpen}>
                  <SheetTrigger asChild>
                    <Button
                      type="button"
                      variant="outline"
                      size="icon-sm"
                      className="border-slate-700 bg-slate-900 text-slate-200 lg:hidden"
                      aria-label="Open navigation menu"
                    >
                      <Menu className="size-4" />
                    </Button>
                  </SheetTrigger>
                  <SheetContent
                    side="left"
                    className="w-72 border-slate-800 bg-[#090B10] p-0 text-slate-100"
                  >
                    <div className="flex h-14 items-center border-b border-slate-800 px-4">
                      <SheetTitle className="text-sm font-semibold text-white">
                        AegisPay Ops Console
                      </SheetTitle>
                    </div>
                    <AdminNavList
                      pathname={pathname}
                      reconCount={reconCount}
                      openCbCount={openCbCount}
                      onNavigate={() => setMobileOpen(false)}
                    />
                  </SheetContent>
                </Sheet>

                <div className="flex items-center gap-2 text-xs font-mono text-slate-400">
                  <span className="text-slate-500">BACK OFFICE</span>
                  <span>/</span>
                  <span className="text-slate-200">
                    {ADMIN_NAV_ITEMS.find((i) =>
                      i.matchExact
                        ? pathname === i.href
                        : pathname.startsWith(i.href)
                    )?.label ?? "Console"}
                  </span>
                </div>
              </div>

              <div className="flex items-center gap-2">
                <Button
                  variant="ghost"
                  size="sm"
                  asChild
                  className="hidden text-xs text-slate-300 hover:bg-slate-800 hover:text-white sm:inline-flex"
                >
                  <Link href="/status">System Status</Link>
                </Button>
                <ThemeToggle className="border-slate-700 bg-slate-900 text-slate-200 hover:bg-slate-800" />
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={handleLogout}
                  disabled={loggingOut}
                  className="border-slate-700 bg-slate-900 text-slate-200 hover:bg-slate-800 lg:hidden"
                >
                  <LogOut className="size-3.5" />
                  <span>Sign Out</span>
                </Button>
              </div>
            </div>

            <main className="flex-1 p-4 md:p-6 lg:p-8">
              <div className="mx-auto w-full max-w-7xl">{children}</div>
            </main>
          </div>
        </div>
      </div>
    </AdminContextProvider>
  );
}
