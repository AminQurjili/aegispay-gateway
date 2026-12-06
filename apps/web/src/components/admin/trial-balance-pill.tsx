import Link from "next/link";
import { AlertTriangle, CheckCircle2 } from "lucide-react";
import { cn } from "@/lib/utils";

export interface TrialBalancePillProps {
  isBalanced: boolean;
  href?: string;
  className?: string;
}

export function TrialBalancePill({
  isBalanced,
  href = "/admin/ledger",
  className,
}: TrialBalancePillProps) {
  const content = (
    <span
      data-testid="trial-balance-pill"
      data-balanced={String(isBalanced)}
      className={cn(
        "inline-flex items-center gap-2 rounded-full border px-3 py-1 font-mono text-xs font-semibold tracking-tight transition-colors",
        isBalanced
          ? "border-emerald-500/35 bg-emerald-500/12 text-emerald-400 hover:bg-emerald-500/18"
          : "animate-pulse border-rose-500/50 bg-rose-500/20 text-rose-300 hover:bg-rose-500/25",
        className
      )}
    >
      {isBalanced ? (
        <CheckCircle2 className="size-3.5 text-emerald-400" />
      ) : (
        <AlertTriangle className="size-3.5 text-rose-400" />
      )}
      <span>
        {isBalanced
          ? "BALANCED • 0.00 VARIANCE"
          : "UNBALANCED • VARIANCE ALERT"}
      </span>
    </span>
  );

  if (href) {
    return (
      <Link href={href} aria-label="Inspect global trial balance">
        {content}
      </Link>
    );
  }

  return content;
}
