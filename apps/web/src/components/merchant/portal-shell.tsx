"use client";

import { useEffect, useState, type ReactNode } from "react";
import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Activity,
  ArrowLeftRight,
  CreditCard,
  KeyRound,
  Landmark,
  LayoutDashboard,
  LogOut,
  Menu,
  PanelLeftClose,
  PanelLeftOpen,
  PlusCircle,
  Settings,
  ShieldAlert,
  User as UserIcon,
  Webhook,
} from "lucide-react";
import { toast } from "sonner";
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
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { Skeleton } from "@/components/ui/skeleton";
import { ThemeToggle } from "@/components/theme-toggle";
import { portalQueryKeys } from "@/components/merchant/portal-api";
import { SandboxCheckoutModal } from "@/components/merchant/sandbox-checkout-modal";
import { ApiError } from "@/lib/api-client";
import {
  getCurrentUser,
  hasAdminRole,
  logoutSession,
} from "@/lib/auth";
import { cn } from "@/lib/utils";

interface NavItem {
  label: string;
  href: string;
  icon: React.ComponentType<{ className?: string }>;
  matchExact?: boolean;
}

const PORTAL_NAV_ITEMS: readonly NavItem[] = [
  {
    label: "Overview",
    href: "/dashboard",
    icon: LayoutDashboard,
    matchExact: true,
  },
  {
    label: "Payments",
    href: "/dashboard/payments",
    icon: CreditCard,
  },
  {
    label: "Balances & Ledger",
    href: "/dashboard/balances",
    icon: Landmark,
  },
  {
    label: "API Keys",
    href: "/dashboard/developers/api-keys",
    icon: KeyRound,
  },
  {
    label: "Webhooks",
    href: "/dashboard/developers/webhooks",
    icon: Webhook,
  },
  {
    label: "Settings",
    href: "/dashboard/settings",
    icon: Settings,
  },
] as const;

function isNavItemActive(pathname: string, item: NavItem): boolean {
  if (item.matchExact) {
    return pathname === item.href;
  }
  return pathname === item.href || pathname.startsWith(`${item.href}/`);
}

export function PortalShell({ children }: { children: ReactNode }) {
  const pathname = usePathname();
  const router = useRouter();
  const queryClient = useQueryClient();

  const [collapsed, setCollapsed] = useState(false);
  const [mobileOpen, setMobileOpen] = useState(false);
  const [sandboxModalOpen, setSandboxModalOpen] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);

  const {
    data: user,
    isLoading,
    isError,
    error,
  } = useQuery({
    queryKey: portalQueryKeys.authMe,
    queryFn: getCurrentUser,
    retry: false,
  });

  useEffect(() => {
    if (isError) {
      const isUnauthorized =
        error instanceof ApiError && error.status === 401;
      if (isUnauthorized || error) {
        const nextParam = encodeURIComponent(pathname || "/dashboard");
        router.replace(`/login?next=${nextParam}`);
      }
    }
  }, [isError, error, pathname, router]);

  async function handleLogout() {
    setLoggingOut(true);
    try {
      await logoutSession();
      queryClient.clear();
      router.replace("/login");
    } catch {
      toast.error("Failed to sign out cleanly");
      setLoggingOut(false);
    }
  }

  if (isLoading || (isError && !user)) {
    return (
      <div className="flex min-h-screen bg-background">
        <aside className="hidden w-64 shrink-0 border-r border-sidebar-border bg-sidebar p-4 lg:block">
          <Skeleton className="h-8 w-36" />
          <div className="mt-8 space-y-2">
            {Array.from({ length: 6 }).map((_, idx) => (
              <Skeleton key={idx} className="h-9 w-full" />
            ))}
          </div>
        </aside>
        <div className="flex flex-1 flex-col">
          <header className="flex h-14 items-center justify-between border-b px-6">
            <Skeleton className="h-5 w-44" />
            <Skeleton className="h-8 w-28" />
          </header>
          <main className="flex-1 space-y-4 p-6">
            <Skeleton className="h-8 w-64" />
            <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
              {Array.from({ length: 4 }).map((_, idx) => (
                <Skeleton key={idx} className="h-28 w-full" />
              ))}
            </div>
          </main>
        </div>
      </div>
    );
  }

  if (!user) {
    return null;
  }

  if (hasAdminRole(user) && !user.merchant_id) {
    return (
      <div
        className="flex min-h-screen items-center justify-center bg-background p-6"
        data-testid="admin-role-switch-banner"
      >
        <Card className="w-full max-w-lg border-amber-500/30">
          <CardHeader>
            <div className="flex items-center gap-2 text-amber-600 dark:text-amber-400">
              <ShieldAlert className="size-5" />
              <span className="text-xs font-semibold uppercase tracking-wider">
                Back Office Session Detected
              </span>
            </div>
            <CardTitle className="text-xl">
              Merchant Portal Requires a Merchant Tenant
            </CardTitle>
            <CardDescription>
              You are signed in as{" "}
              <span className="font-mono font-medium text-foreground">
                {user.email}
              </span>{" "}
              ({user.role}), which is an internal platform operator account
              without a bound merchant ID.
            </CardDescription>
          </CardHeader>
          <CardContent className="flex flex-wrap gap-3">
            <Button asChild>
              <Link href="/admin">
                <ArrowLeftRight className="size-4" />
                <span>Switch to Back Office (/admin)</span>
              </Link>
            </Button>
            <Button
              type="button"
              variant="outline"
              onClick={handleLogout}
              disabled={loggingOut}
            >
              <LogOut className="size-4" />
              <span>Sign Out</span>
            </Button>
          </CardContent>
        </Card>
      </div>
    );
  }

  const sidebarContent = (isMobile: boolean) => (
    <div className="flex h-full flex-col">
      <div
        className={cn(
          "flex h-14 items-center border-b border-sidebar-border px-4",
          !isMobile && collapsed ? "justify-center px-2" : "justify-between"
        )}
      >
        <Link
          href="/dashboard"
          className="flex items-center gap-2.5 overflow-hidden"
          onClick={() => isMobile && setMobileOpen(false)}
        >
          <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-primary text-primary-foreground shadow-xs">
            <Activity className="size-4" />
          </span>
          {(isMobile || !collapsed) && (
            <div className="flex flex-col leading-none">
              <span className="font-heading text-sm font-semibold tracking-tight text-sidebar-foreground">
                AegisPay
              </span>
              <span className="text-[10px] font-medium uppercase tracking-widest text-muted-foreground">
                Merchant Portal
              </span>
            </div>
          )}
        </Link>
      </div>

      <div className="p-3">
        <Button
          type="button"
          size={isMobile || !collapsed ? "default" : "icon"}
          className={cn(
            "w-full justify-start gap-2",
            !isMobile && collapsed && "justify-center px-0"
          )}
          onClick={() => {
            setSandboxModalOpen(true);
            if (isMobile) setMobileOpen(false);
          }}
          data-testid="sandbox-quick-create-btn"
          aria-label="Create Payment Link"
        >
          <PlusCircle className="size-4 shrink-0" />
          {(isMobile || !collapsed) && <span>Create Payment Link</span>}
        </Button>
      </div>

      <nav
        aria-label="Merchant portal navigation"
        className="flex-1 space-y-1 px-3 py-1"
      >
        {PORTAL_NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          const active = isNavItemActive(pathname, item);
          return (
            <Link
              key={item.href}
              href={item.href}
              onClick={() => isMobile && setMobileOpen(false)}
              title={!isMobile && collapsed ? item.label : undefined}
              className={cn(
                "flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm font-medium transition-colors",
                active
                  ? "bg-sidebar-accent text-sidebar-accent-foreground"
                  : "text-sidebar-foreground/75 hover:bg-sidebar-accent/50 hover:text-sidebar-foreground",
                !isMobile && collapsed && "justify-center px-0"
              )}
            >
              <Icon className="size-4 shrink-0" />
              {(isMobile || !collapsed) && (
                <span className="truncate">{item.label}</span>
              )}
            </Link>
          );
        })}
      </nav>

      <div className="border-t border-sidebar-border p-3">
        {(isMobile || !collapsed) && (
          <div className="rounded-lg border border-sidebar-border bg-background/60 px-3 py-2 text-xs">
            <p className="truncate font-medium text-foreground">
              {user.merchant_name || "Merchant Tenant"}
            </p>
            <p className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">
              {user.merchant_id ?? "—"}
            </p>
          </div>
        )}
      </div>
    </div>
  );

  return (
    <div className="flex min-h-screen bg-background text-foreground">
      {/* Desktop Sidebar */}
      <aside
        className={cn(
          "hidden shrink-0 border-r border-sidebar-border bg-sidebar transition-[width] duration-200 lg:flex lg:flex-col",
          collapsed ? "w-16" : "w-64"
        )}
      >
        {sidebarContent(false)}
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        {/* Top Header */}
        <header className="sticky top-0 z-30 flex h-14 items-center justify-between gap-3 border-b bg-background/95 px-4 backdrop-blur-xs lg:px-6">
          <div className="flex items-center gap-2">
            {/* Mobile Sheet Trigger */}
            <Sheet open={mobileOpen} onOpenChange={setMobileOpen}>
              <SheetTrigger asChild>
                <Button
                  type="button"
                  variant="outline"
                  size="icon"
                  className="lg:hidden"
                  aria-label="Open navigation menu"
                >
                  <Menu className="size-4" />
                </Button>
              </SheetTrigger>
              <SheetContent side="left" className="w-64 bg-sidebar p-0">
                <SheetHeader className="sr-only">
                  <SheetTitle>Merchant Portal Navigation</SheetTitle>
                </SheetHeader>
                {sidebarContent(true)}
              </SheetContent>
            </Sheet>

            {/* Desktop Sidebar Collapse Toggle */}
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="hidden lg:inline-flex"
              onClick={() => setCollapsed((prev) => !prev)}
              aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
            >
              {collapsed ? (
                <PanelLeftOpen className="size-4" />
              ) : (
                <PanelLeftClose className="size-4" />
              )}
            </Button>

            <div className="flex items-center gap-2">
              <span className="hidden text-sm font-medium text-foreground sm:inline">
                {user.merchant_name || "Merchant Workspace"}
              </span>
              <Badge
                variant="outline"
                data-testid="environment-badge"
                className="border-amber-500/30 bg-amber-500/12 font-mono text-[11px] font-semibold uppercase tracking-wider text-amber-700 dark:text-amber-400"
              >
                SANDBOX
              </Badge>
            </div>
          </div>

          <div className="flex items-center gap-2">
            {hasAdminRole(user) && (
              <Button variant="outline" size="sm" asChild>
                <Link href="/admin">
                  <ArrowLeftRight className="size-3.5" />
                  <span className="hidden sm:inline">Admin Back Office</span>
                </Link>
              </Button>
            )}

            <ThemeToggle />

            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  className="gap-2"
                  data-testid="user-menu-trigger"
                >
                  <UserIcon className="size-3.5 text-muted-foreground" />
                  <span className="hidden max-w-44 truncate text-xs sm:inline">
                    {user.email}
                  </span>
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" className="w-56">
                <DropdownMenuLabel className="space-y-0.5">
                  <p className="truncate text-xs font-medium text-foreground">
                    {user.email}
                  </p>
                  <p className="font-mono text-[11px] text-muted-foreground">
                    {user.role}
                  </p>
                </DropdownMenuLabel>
                <DropdownMenuSeparator />
                <DropdownMenuItem asChild>
                  <Link href="/dashboard/settings">
                    <Settings className="size-4" />
                    <span>Merchant Settings</span>
                  </Link>
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  variant="destructive"
                  onClick={handleLogout}
                  disabled={loggingOut}
                  data-testid="logout-btn"
                >
                  <LogOut className="size-4" />
                  <span>{loggingOut ? "Signing out..." : "Sign Out"}</span>
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        </header>

        <main className="flex-1 p-4 lg:p-6">{children}</main>
      </div>

      <SandboxCheckoutModal
        open={sandboxModalOpen}
        onOpenChange={setSandboxModalOpen}
      />
    </div>
  );
}
