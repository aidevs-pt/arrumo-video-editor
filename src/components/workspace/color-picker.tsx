"use client";

import { Check, Plus } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import { useLocale } from "@/lib/locale-provider";
import { cn } from "@/lib/utils";

/** Colors that stay distinct from each other and from the cobalt rail, with the names screen readers announce. */
export const SWATCHES = ["#E86AA8", "#4BA3F2", "#3DBB6B", "#E55D4D", "#C68820", "#138778", "#6974D6", "#AB5980"];
const SWATCH_NAMES = ["pink", "blue", "green", "red", "amber", "teal", "indigo", "plum"] as const;

/** A preset color chosen at random, for things that should be told apart from the start. */
export function randomSwatch() {
  return SWATCHES[Math.floor(Math.random() * SWATCHES.length)];
}

const tile = "relative grid aspect-square w-full place-items-center rounded-thumb outline-offset-2 transition-transform duration-(--duration-press) hover:scale-105 focus-visible:outline-2 focus-visible:outline-attention disabled:opacity-50 disabled:hover:scale-100 motion-reduce:transition-none";

/** Eight named presets and a ninth tile for any other color. The ninth tile stays an empty "add"
 * tile until a custom color is chosen, so no color is ever shown that the person did not pick.
 * `value` is `#RRGGBB` or null; `onChange` receives the same. */
export function ColorPicker({ value, onChange, label, customLabel, noneLabel, disabled }: {
  value: string | null;
  onChange: (color: string | null) => void;
  label: string;
  customLabel: string;
  /** Omit to require a color. */
  noneLabel?: string;
  disabled?: boolean;
}) {
  const { messages: { common } } = useLocale();
  const current = value?.toUpperCase() ?? null;
  const isCustom = current !== null && !SWATCHES.includes(current);
  const [draft, setDraft] = useState(isCustom ? current : null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => { if (isCustom) setDraft(current); }, [current, isCustom]);
  const shownCustom = isCustom ? current : draft;

  return <div className="flex flex-col gap-3">
    {/* All nine tiles share one row; on narrow dialogs they shrink instead of wrapping one tile alone. */}
    <div role="radiogroup" aria-label={label} className="grid grid-cols-[repeat(9,minmax(0,2rem))] gap-[clamp(0.25rem,1.5vw,0.5rem)]">
      {SWATCHES.map((swatch, index) => {
        const selected = current === swatch;
        return <button key={swatch} type="button" role="radio" aria-checked={selected} disabled={disabled}
          aria-label={common.colors[SWATCH_NAMES[index]]} title={common.colors[SWATCH_NAMES[index]]}
          onClick={() => onChange(swatch)} className={cn(tile, "text-white", selected && "outline-2 outline-foreground")}
          style={{ backgroundColor: swatch }}>
          {selected && <Check className="size-4" strokeWidth={3} />}
        </button>;
      })}
      <button type="button" role="radio" aria-checked={isCustom} disabled={disabled}
        aria-label={isCustom ? `${customLabel}, ${current}` : common.addCustomColor} title={isCustom ? customLabel : common.addCustomColor}
        onClick={() => input.current?.click()}
        className={cn(tile, shownCustom ? "text-white" : "border border-dashed border-line-strong text-muted-foreground hover:border-foreground hover:text-foreground",
          isCustom && "outline-2 outline-foreground")}
        style={shownCustom ? { backgroundColor: shownCustom } : undefined}>
        {isCustom ? <Check className="size-4" strokeWidth={3} /> : !shownCustom && <Plus className="size-4" />}
      </button>
      <input ref={input} type="color" tabIndex={-1} aria-hidden="true" disabled={disabled}
        className="pointer-events-none absolute size-0 opacity-0"
        value={shownCustom ?? "#2337B4"}
        onChange={(event) => setDraft(event.target.value.toUpperCase())}
        onBlur={(event) => { const next = event.target.value.toUpperCase(); if (next !== current) onChange(next); }} />
    </div>
    {(isCustom || noneLabel) && <div className="flex min-h-8 items-center justify-between gap-3 text-sm">
      <span className="text-muted-foreground tabular-nums">{isCustom ? `${customLabel} ${current}` : ""}</span>
      {noneLabel && <Button type="button" size="sm" variant="ghost" onClick={() => onChange(null)} disabled={disabled || current === null}>{noneLabel}</Button>}
    </div>}
  </div>;
}

/** A single color as a field: the swatch and its hex value, opening the system picker on click. */
export function ColorField({ id, value, onChange, disabled }: {
  id: string;
  value: string;
  onChange: (color: string) => void;
  disabled?: boolean;
}) {
  return <div className="relative flex h-(--control-h) items-center gap-2.5 rounded-md border border-input bg-card px-2 text-sm tabular-nums focus-within:outline-2 focus-within:outline-attention has-disabled:opacity-50">
    <span aria-hidden="true" className="size-6 shrink-0 rounded-xs border border-black/10" style={{ backgroundColor: value }} />
    <span>{value.toUpperCase()}</span>
    <input id={id} type="color" disabled={disabled} value={value.toLowerCase()}
      className="absolute inset-0 size-full cursor-pointer opacity-0 disabled:cursor-not-allowed"
      onChange={(event) => onChange(event.target.value.toUpperCase())} />
  </div>;
}
