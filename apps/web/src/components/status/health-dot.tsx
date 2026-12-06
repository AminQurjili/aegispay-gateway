import { cn } from "@/lib/utils";

export interface HealthDotProps {
  status: "healthy" | "degraded" | "down";
  label?: string;
  className?: string;
}

const HEALTH_COLORS: Record<HealthDotProps["status"], string> = {
  healthy: "bg-emerald-500",
  degraded: "bg-amber-500",
  down: "bg-rose-500",
};

export function HealthDot({ status, label, className }: HealthDotProps) {
  return (
    <span
      className={cn("inline-flex items-center gap-1.5 text-xs", className)}
      role="status"
      aria-label={label ?? `Service status: ${status}`}
    >
      <span
        className={cn("size-2 rounded-full", HEALTH_COLORS[status])}
        aria-hidden="true"
      />
      {label ? <span>{label}</span> : null}
    </span>
  );
}
