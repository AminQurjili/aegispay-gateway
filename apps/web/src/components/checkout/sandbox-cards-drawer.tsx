"use client";

import { useState } from "react";
import { ChevronDown, ChevronRight, FlaskConical } from "lucide-react";
import {
  MAGIC_CARDS,
  type MagicCardPreset,
} from "@/components/public/magic-cards";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const TONE_CLASSES: Record<MagicCardPreset["badgeTone"], string> = {
  emerald:
    "border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400",
  sky: "border-sky-500/30 bg-sky-500/12 text-sky-700 dark:text-sky-400",
  amber:
    "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400",
  orange:
    "border-orange-500/30 bg-orange-500/12 text-orange-700 dark:text-orange-400",
  rose: "border-rose-500/30 bg-rose-500/12 text-rose-700 dark:text-rose-400",
};

export interface SandboxCardsDrawerProps {
  onSelectCard: (card: MagicCardPreset) => void;
  disabled?: boolean;
}

export function SandboxCardsDrawer({
  onSelectCard,
  disabled = false,
}: SandboxCardsDrawerProps) {
  const [open, setOpen] = useState(false);

  return (
    <div
      className="rounded-xl border border-dashed border-border bg-muted/30"
      data-testid="sandbox-cards-drawer"
    >
      <button
        type="button"
        onClick={() => setOpen((prev) => !prev)}
        aria-expanded={open}
        data-testid="sandbox-cards-drawer-toggle"
        className="flex w-full items-center justify-between gap-2 px-4 py-3 text-left text-xs font-medium text-foreground transition-colors hover:bg-muted/50"
      >
        <span className="flex items-center gap-2">
          <FlaskConical className="size-4 text-primary" aria-hidden="true" />
          <span>Sandbox Magic Test Cards (6 Deterministic Scenarios)</span>
        </span>
        {open ? (
          <ChevronDown className="size-4 text-muted-foreground" />
        ) : (
          <ChevronRight className="size-4 text-muted-foreground" />
        )}
      </button>

      {open && (
        <div className="space-y-2 border-t border-border/70 p-3">
          {MAGIC_CARDS.map((card) => (
            <div
              key={card.shortId}
              className="flex flex-col justify-between gap-2 rounded-lg border border-border/80 bg-background p-2.5 sm:flex-row sm:items-center"
            >
              <div className="min-w-0 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs font-semibold text-foreground">
                    {card.label}
                  </span>
                  <Badge
                    variant="outline"
                    className={cn(
                      "font-mono text-[10px]",
                      TONE_CLASSES[card.badgeTone]
                    )}
                  >
                    {card.expectedOutcome}
                  </Badge>
                </div>
                <p className="font-mono text-[11px] text-muted-foreground tabular-nums">
                  {card.formattedPan} • {card.expiry} • CVC {card.cvc}
                </p>
              </div>

              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={disabled}
                onClick={() => onSelectCard(card)}
                data-testid={`fill-magic-card-${card.shortId}`}
                className="shrink-0"
              >
                Fill Card
              </Button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
