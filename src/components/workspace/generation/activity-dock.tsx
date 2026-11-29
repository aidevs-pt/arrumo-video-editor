"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";
import { useLocale } from "@/lib/locale-provider";

const storageKey = "arrumo:run-activity-width";
const min = 272;
const max = 480;
const clamp = (value: number) => Math.min(max, Math.max(min, Math.round(value)));

/** The run's activity column. On a wide run page it docks beside the work, stays in view while the
 * work scrolls, and can be widened from its start edge by dragging or with the arrow keys. */
export function ActivityDock({ children }: { children: ReactNode }) {
  const { messages: { productionPlan: copy } } = useLocale();
  const [width, setWidth] = useState(min);
  const drag = useRef<{ x: number; width: number }>(null);
  const dock = useRef<HTMLDivElement>(null);
  // The row's grid sizes this column, so the width lives on the row.
  useEffect(() => { dock.current?.parentElement?.style.setProperty("--activity-w", `${width}px`); }, [width]);

  useEffect(() => {
    try {
      const saved = Number(localStorage.getItem(storageKey));
      if (saved) setWidth(clamp(saved));
    } catch {}
  }, []);

  function commit(next: number) {
    const value = clamp(next);
    setWidth(value);
    try { localStorage.setItem(storageKey, String(value)); } catch {}
  }

  return (
    <div ref={dock}
      className="relative min-w-0 @min-[84rem]/plan:sticky @min-[84rem]/plan:top-20 @min-[84rem]/plan:max-h-[calc(100svh-6rem)] @min-[84rem]/plan:overflow-y-auto @min-[84rem]/plan:ps-3">
      <div role="separator" aria-orientation="vertical" tabIndex={0}
        aria-label={copy.resizeActivity} title={copy.resizeActivity}
        aria-valuemin={min} aria-valuemax={max} aria-valuenow={width}
        className="group absolute inset-y-0 start-0 hidden w-3 cursor-col-resize touch-none outline-none @min-[84rem]/plan:block"
        onKeyDown={(event) => {
          // The panel sits at the end of the row, so moving its edge toward the start widens it.
          const step = event.shiftKey ? 64 : 16;
          const toStart = event.key === "ArrowLeft" ? 1 : event.key === "ArrowRight" ? -1 : 0;
          if (!toStart) return;
          event.preventDefault();
          commit(width + (document.dir === "rtl" ? -toStart : toStart) * step);
        }}
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = { x: event.clientX, width };
        }}
        onPointerMove={(event) => {
          if (!drag.current) return;
          const moved = drag.current.x - event.clientX;
          setWidth(clamp(drag.current.width + (document.dir === "rtl" ? -moved : moved)));
        }}
        onPointerUp={() => { if (drag.current) { drag.current = null; commit(width); } }}>
        <span aria-hidden="true" className="absolute inset-y-0 start-1 w-px bg-white/25 transition-colors group-hover:bg-white group-focus-visible:w-0.5 group-focus-visible:bg-white" />
      </div>
      {children}
    </div>
  );
}
