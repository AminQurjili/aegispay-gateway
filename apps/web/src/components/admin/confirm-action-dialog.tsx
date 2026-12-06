"use client";

import { AlertTriangle, ShieldAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { cn } from "@/lib/utils";

export interface ConfirmActionDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  impactSummary: string;
  confirmLabel: string;
  variant?: "destructive" | "warning" | "default";
  isPending?: boolean;
  onConfirm: () => void;
  testId?: string;
}

export function ConfirmActionDialog({
  open,
  onOpenChange,
  title,
  description,
  impactSummary,
  confirmLabel,
  variant = "destructive",
  isPending = false,
  onConfirm,
  testId = "confirm-action-dialog",
}: ConfirmActionDialogProps) {
  const isDestructive = variant === "destructive";
  const isWarning = variant === "warning";

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="sm:max-w-md border-border/80"
        data-testid={testId}
      >
        <DialogHeader>
          <div className="flex items-center gap-2.5">
            <div
              className={cn(
                "flex size-9 shrink-0 items-center justify-center rounded-lg border",
                isDestructive &&
                  "border-rose-500/30 bg-rose-500/12 text-rose-500",
                isWarning &&
                  "border-amber-500/30 bg-amber-500/12 text-amber-500",
                !isDestructive &&
                  !isWarning &&
                  "border-emerald-500/30 bg-emerald-500/12 text-emerald-500"
              )}
            >
              {isDestructive ? (
                <ShieldAlert className="size-4" />
              ) : (
                <AlertTriangle className="size-4" />
              )}
            </div>
            <div>
              <DialogTitle>{title}</DialogTitle>
            </div>
          </div>
          <DialogDescription className="pt-1">{description}</DialogDescription>
        </DialogHeader>

        <div
          className={cn(
            "rounded-lg border px-3 py-2.5 text-xs leading-relaxed",
            isDestructive &&
              "border-rose-500/30 bg-rose-500/8 text-rose-700 dark:text-rose-300",
            isWarning &&
              "border-amber-500/30 bg-amber-500/8 text-amber-800 dark:text-amber-300",
            !isDestructive &&
              !isWarning &&
              "border-border bg-muted/50 text-muted-foreground"
          )}
        >
          <span className="font-semibold uppercase tracking-wider text-[10px] block mb-0.5">
            Operational &amp; Audit Impact
          </span>
          {impactSummary}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            disabled={isPending}
            onClick={() => onOpenChange(false)}
          >
            Cancel
          </Button>
          <Button
            type="button"
            variant={isDestructive ? "destructive" : "default"}
            disabled={isPending}
            onClick={onConfirm}
            data-testid={`${testId}-confirm`}
            className={cn(
              isWarning &&
                "bg-amber-500 text-slate-950 hover:bg-amber-400"
            )}
          >
            {isPending ? "Executing..." : confirmLabel}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
