import type { ReactNode } from "react";
import Link from "next/link";
import { Lock, ShieldCheck } from "lucide-react";
import { ThemeToggle } from "@/components/theme-toggle";

export default function HostedCheckoutLayout({
  children,
}: {
  children: ReactNode;
}) {
  return (
    <div className="flex min-h-screen flex-col bg-background text-foreground">
      <header className="border-b border-border/80 bg-card/70 backdrop-blur-md print:hidden">
        <div className="mx-auto flex h-14 max-w-5xl items-center justify-between gap-3 px-4 sm:px-6">
          <Link
            href="/"
            className="flex items-center gap-2 rounded-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <span className="flex size-7 items-center justify-center rounded-md border border-primary/25 bg-primary/12 text-primary">
              <ShieldCheck className="size-4" aria-hidden="true" />
            </span>
            <span className="text-sm font-semibold tracking-tight text-foreground">
              AegisPay Checkout
            </span>
          </Link>

          <div className="flex items-center gap-2.5">
            <div
              className="inline-flex items-center gap-1.5 rounded-full border border-emerald-500/25 bg-emerald-500/10 px-2.5 py-1 text-[11px] font-medium text-emerald-700 dark:text-emerald-400"
              data-testid="checkout-pci-seal"
            >
              <Lock className="size-3 shrink-0" aria-hidden="true" />
              <span className="hidden xs:inline sm:inline">
                256-bit TLS • Isolated PCI Vault
              </span>
              <span className="sm:hidden">PCI Vault</span>
            </div>
            <ThemeToggle className="size-8" />
          </div>
        </div>
      </header>

      <main className="flex-1">{children}</main>

      <footer className="border-t border-border/70 bg-card/40 py-4 text-center text-[11px] text-muted-foreground print:hidden">
        <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-center gap-x-4 gap-y-1 px-4">
          <span>PCI DSS v4.0.1 Zero-PAN Checkout</span>
          <span aria-hidden="true">•</span>
          <span>Strict CSP script-src &apos;self&apos;</span>
          <span aria-hidden="true">•</span>
          <span>Zero Third-Party Scripts</span>
        </div>
      </footer>
    </div>
  );
}
