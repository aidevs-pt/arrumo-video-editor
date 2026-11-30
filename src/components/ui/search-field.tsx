"use client";

import { Search, X } from "lucide-react";
import { useRef } from "react";
import { Input } from "@/components/ui/input";
import { useLocale } from "@/lib/locale-provider";
import { cn } from "@/lib/utils";

/** A filter field: search icon, the label as placeholder, and a clear button (or Escape) once
 * something is typed. */
export function SearchField({ value, onChange, label, className, inputClassName }: {
  value: string;
  onChange: (value: string) => void;
  /** Names the field and is its placeholder. */
  label: string;
  className?: string;
  inputClassName?: string;
}) {
  const { messages: { common } } = useLocale();
  const input = useRef<HTMLInputElement>(null);
  return (
    <div className={cn("relative", className)}>
      <Search aria-hidden="true" className="pointer-events-none absolute start-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
      <Input ref={input} type="search" value={value} placeholder={label} aria-label={label}
        className={cn("ps-9 [&::-webkit-search-cancel-button]:hidden", value && "pe-9", inputClassName)}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape" && value) {
            event.stopPropagation();
            onChange("");
          }
        }} />
      {value && (
        <button type="button" aria-label={common.clearSearch} title={common.clearSearch}
          className="absolute end-1.5 top-1/2 grid size-7 -translate-y-1/2 place-items-center rounded-sm text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
          onClick={() => { onChange(""); input.current?.focus(); }}>
          <X className="size-4" aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
