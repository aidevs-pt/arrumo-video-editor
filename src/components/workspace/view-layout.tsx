"use client";

import { LayoutGrid, List } from "lucide-react";
import { useEffect, useState, type CSSProperties } from "react";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { useLocale } from "@/lib/locale-provider";
import { cn } from "@/lib/utils";

export type ViewLayout = "list" | "grid";
type ViewPreference = { layout: ViewLayout; size: number };

/** Minimum card widths for the three card sizes, in rem. */
const videoCardSizes = [11, 15, 20] as const;

/** Grid or list, and card size, remembered per view on this computer. Read on mount, before the view's
 * data arrives, so a list never redraws as a grid after it appears. */
export function useViewLayout(view: string, fallback: ViewLayout = "list", cardSizes: readonly number[] = videoCardSizes) {
  const key = `arrumo:view:${view}`;
  const [preference, setPreference] = useState<ViewPreference>({ layout: fallback, size: 1 });
  useEffect(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(key) ?? "{}");
      setPreference({
        layout: saved.layout === "grid" || saved.layout === "list" ? saved.layout : fallback,
        size: [0, 1, 2].includes(saved.size) ? saved.size : 1,
      });
    } catch {}
  }, [key, fallback]);
  function update(change: Partial<ViewPreference>) {
    setPreference((current) => {
      const next = { ...current, ...change };
      try { localStorage.setItem(key, JSON.stringify(next)); } catch {}
      return next;
    });
  }
  return {
    ...preference,
    setLayout: (layout: ViewLayout) => update({ layout }),
    setSize: (size: number) => update({ size }),
    /** Spread on the list: `data-layout` drives the row/card styles, `--card-min` the grid columns. */
    listProps: {
      "data-layout": preference.layout,
      style: { "--card-min": `${cardSizes[preference.size]}rem` } as CSSProperties,
    },
  };
}

/** Classes for a list that becomes an auto-fill card grid in grid mode. Rows inside use
 * `group-data-[layout=grid]/view:` variants to stack as cards. */
export const viewListClass = "group/view data-[layout=list]:divide-y data-[layout=list]:border-y data-[layout=grid]:grid data-[layout=grid]:grid-cols-[repeat(auto-fill,minmax(min(var(--card-min),100%),1fr))] data-[layout=grid]:gap-4";

/** Grid/list switch, with the card-size slider beside it in grid mode only. */
export function ViewLayoutControls({ layout, size, onLayout, onSize, className }: {
  layout: ViewLayout;
  size: number;
  onLayout: (layout: ViewLayout) => void;
  onSize: (size: number) => void;
  className?: string;
}) {
  const { messages: { viewLayout: copy } } = useLocale();
  return (
    <div className={cn("flex items-center gap-3", className)}>
      {layout === "grid" && (
        <input type="range" min={0} max={2} step={1} value={size} aria-label={copy.cardSize} title={copy.cardSize}
          aria-valuetext={[copy.small, copy.medium, copy.large][size]}
          onChange={(event) => onSize(Number(event.target.value))} className="h-6 w-24 accent-primary" />
      )}
      <ToggleGroup type="single" variant="outline" value={layout} aria-label={copy.layout}
        onValueChange={(value) => { if (value) onLayout(value as ViewLayout); }}>
        <ToggleGroupItem value="list" aria-label={copy.list} title={copy.list}><List /></ToggleGroupItem>
        <ToggleGroupItem value="grid" aria-label={copy.grid} title={copy.grid}><LayoutGrid /></ToggleGroupItem>
      </ToggleGroup>
    </div>
  );
}
