"use client";

import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "@/lib/utils";

/** Mutually exclusive options that each need a sentence of explanation: cards with a radio mark. */
export function ChoiceCards<T extends string>({ value, options, onChange, disabled, className, ...label }: {
  value: T;
  options: { value: T; title: ReactNode; hint: ReactNode; icon?: LucideIcon }[];
  onChange: (value: T) => void;
  disabled?: boolean;
  className?: string;
} & ({ "aria-label": string } | { "aria-labelledby": string })) {
  return <div role="radiogroup" {...label} className={cn("grid gap-3 sm:grid-cols-2", className)}>
    {options.map(({ value: option, title, hint, icon: Icon }) => {
      const selected = value === option;
      return <button key={option} type="button" role="radio" aria-checked={selected} disabled={disabled}
        onClick={() => onChange(option)}
        className={cn("flex flex-col gap-1 rounded-md border bg-card p-4 text-start transition-colors duration-(--duration-press) focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-attention disabled:opacity-50 motion-reduce:transition-none",
          selected ? "border-primary ring-1 ring-primary" : "hover:border-foreground/40")}>
        <span className="flex items-center justify-between gap-3 font-semibold">
          <span className="flex items-center gap-2">{Icon && <Icon aria-hidden="true" className="size-4 text-muted-foreground" />}{title}</span>
          <span aria-hidden="true" className={cn("grid size-4 shrink-0 place-items-center rounded-full border", selected && "border-primary")}>
            {selected && <span className="size-2 rounded-full bg-primary" />}
          </span>
        </span>
        <span className="text-sm text-muted-foreground">{hint}</span>
      </button>;
    })}
  </div>;
}
