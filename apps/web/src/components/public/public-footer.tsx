import Link from "next/link";
import { Lock, ShieldCheck } from "lucide-react";

export function PublicFooter() {
  return (
    <footer className="border-t border-border/80 bg-card/40">
      <div className="mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
        <div className="grid grid-cols-1 gap-8 md:grid-cols-4">
          <div className="space-y-3 md:col-span-2">
            <div className="flex items-center gap-2">
              <span className="flex size-7 items-center justify-center rounded-md border border-primary/25 bg-primary/12 text-primary">
                <ShieldCheck className="size-4" aria-hidden="true" />
              </span>
              <span className="font-semibold tracking-tight text-foreground">
                AegisPay
              </span>
            </div>
            <p className="max-w-md text-sm text-muted-foreground">
              Deterministic international payment gateway built on Rust, PostgreSQL
              double-entry accounting, and an isolated PCI DSS v4.0.1 tokenization
              boundary.
            </p>
            <div className="inline-flex items-center gap-1.5 rounded-full border border-emerald-500/25 bg-emerald-500/10 px-2.5 py-1 text-xs font-medium text-emerald-700 dark:text-emerald-400">
              <Lock className="size-3" aria-hidden="true" />
              Zero-PAN Core DB • Strangler Fig Phase 1
            </div>
          </div>

          <div className="space-y-2.5">
            <h3 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
              Developer &amp; Trust
            </h3>
            <ul className="space-y-2 text-sm">
              <li>
                <Link
                  href="/sandbox"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  Interactive Sandbox
                </Link>
              </li>
              <li>
                <Link
                  href="/docs"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  API Reference &amp; OpenAPI
                </Link>
              </li>
              <li>
                <Link
                  href="/status"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  System Health &amp; PoPs
                </Link>
              </li>
              <li>
                <Link
                  href="/security"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  PCI Trust Center
                </Link>
              </li>
            </ul>
          </div>

          <div className="space-y-2.5">
            <h3 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
              Operations Surfaces
            </h3>
            <ul className="space-y-2 text-sm">
              <li>
                <Link
                  href="/dashboard"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  Merchant Portal
                </Link>
              </li>
              <li>
                <Link
                  href="/admin"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  Back Office Admin
                </Link>
              </li>
              <li>
                <Link
                  href="/login"
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  Unified Sign-In
                </Link>
              </li>
            </ul>
          </div>
        </div>

        <div className="mt-8 flex flex-col items-start justify-between gap-3 border-t border-border/70 pt-6 text-xs text-muted-foreground sm:flex-row sm:items-center">
          <p>
            Integer minor-unit ledger invariants enforced in PostgreSQL.
            Floating-point financial math prohibited.
          </p>
          <p className="font-mono tabular-nums">
            AEGISPAY V1 • PHASE 1 GATEWAY
          </p>
        </div>
      </div>
    </footer>
  );
}
