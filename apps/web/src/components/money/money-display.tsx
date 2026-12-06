import { formatMinorUnits, type FormatMoneyOptions } from "@/lib/money";
import { cn } from "@/lib/utils";

export interface MoneyDisplayProps extends FormatMoneyOptions {
  amountMinor: number | bigint;
  currency: string;
  colorBySign?: boolean;
  className?: string;
}

export function MoneyDisplay({
  amountMinor,
  currency,
  showSign = false,
  includeCode = false,
  colorBySign = false,
  className,
}: MoneyDisplayProps) {
  const formatted = formatMinorUnits(amountMinor, currency, {
    showSign,
    includeCode,
  });

  const numericSign =
    typeof amountMinor === "bigint"
      ? amountMinor > 0n
        ? 1
        : amountMinor < 0n
          ? -1
          : 0
      : amountMinor > 0
        ? 1
        : amountMinor < 0
          ? -1
          : 0;

  return (
    <span
      className={cn(
        "font-mono tabular-nums tracking-tight",
        colorBySign && numericSign > 0 && "text-emerald-600 dark:text-emerald-400",
        colorBySign && numericSign < 0 && "text-rose-600 dark:text-rose-400",
        className
      )}
    >
      {formatted}
    </span>
  );
}
