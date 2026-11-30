import { invoke } from "@tauri-apps/api/core";
import { StatusNote } from "@/components/ui/status-note";
import { enUS, es, pt } from "date-fns/locale";
import { CalendarDays, X } from "lucide-react";
import { useId, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Calendar } from "@/components/ui/calendar";
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useLocale } from "@/lib/locale-provider";

const calendarLocales = { en: enUS, es, pt } as const;

/** A local calendar day from `YYYY-MM-DD`, and back. */
function day(value: string) {
  const [year, month, date] = value.split("-").map(Number);
  return new Date(year, month - 1, date);
}
function isoDay(value: Date) {
  return [value.getFullYear(), value.getMonth() + 1, value.getDate()].map((part, index) => String(part).padStart(index ? 2 : 4, "0")).join("-");
}

/** A typed day as `YYYY-MM-DD`, or null. Accepts ISO, or the locale's numeric order (month first in
 * English, day first otherwise) with any separator; rejects days that do not exist. */
export function parseTypedDay(text: string, locale: string) {
  const parts = text.trim().split(/\D+/).filter(Boolean).map(Number);
  if (parts.length !== 3) return null;
  const [year, month, date] = String(parts[0]).length === 4 ? parts
    : locale.startsWith("en") ? [parts[2], parts[0], parts[1]] : [parts[2], parts[1], parts[0]];
  if (year < 2000 || year > 2100) return null;
  const value = new Date(year, month - 1, date);
  return value.getFullYear() === year && value.getMonth() === month - 1 && value.getDate() === date ? isoDay(value) : null;
}

/** The date one output is scheduled to publish. Picking a day saves it; the calendar follows the app's language. */
export function OutputDateField({ workspaceId, runId, formatId, savedDate, onSaved }: {
  workspaceId: number;
  runId: number;
  formatId: number;
  savedDate: string;
  onSaved: (date: string) => void;
}) {
  const { locale, messages: { completedVideo: copy } } = useLocale();
  const id = useId();
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState<"saved" | "failed">();
  const [typed, setTyped] = useState("");
  const [typedError, setTypedError] = useState(false);

  async function save(nextDate: string) {
    if (pending) return;
    setPending(true);
    setStatus(undefined);
    try {
      await invoke("set_output_schedule", { workspaceId, runId, formatId, date: nextDate || null });
      onSaved(nextDate);
      setStatus("saved");
    } catch {
      setStatus("failed");
    } finally {
      setPending(false);
    }
  }

  const selected = savedDate ? day(savedDate) : undefined;
  // Short enough for one line in the narrowest column in every language; the year only when it is not this year's.
  const label = selected
    ? new Intl.DateTimeFormat(locale, { weekday: "short", day: "numeric", month: "short",
      ...(selected.getFullYear() !== new Date().getFullYear() && { year: "numeric" }) }).format(selected)
    : copy.notScheduled;

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <Field>
        <FieldLabel htmlFor={id}>{copy.scheduleDate}</FieldLabel>
        <div className="flex items-center gap-1">
          <Popover open={open} onOpenChange={(next) => { setOpen(next); setTyped(""); setTypedError(false); }}>
            <PopoverTrigger asChild>
              <Button id={id} type="button" variant="outline" size="sm" disabled={pending}
                className="w-fit justify-start font-semibold tabular-nums">
                {/* Faded by opacity, not a fixed grey, so they follow the button's colour on hover. */}
                <CalendarDays data-icon="inline-start" className="opacity-70" />
                <span className={selected ? undefined : "font-normal opacity-75"}>{label}</span>
              </Button>
            </PopoverTrigger>
            <PopoverContent className="w-auto p-0" align="start">
              <form className="flex flex-col gap-1.5 border-b p-3" onSubmit={(event) => {
                event.preventDefault();
                const value = parseTypedDay(typed, locale);
                if (!value) { setTypedError(true); return; }
                setOpen(false);
                if (value !== savedDate) void save(value);
              }}>
                <Input aria-label={copy.typeDate} title={copy.typeDate} placeholder={copy.dateFormat} value={typed} inputMode="numeric"
                  aria-invalid={typedError || undefined} className="tabular-nums"
                  onChange={(event) => { setTyped(event.target.value); setTypedError(false); }} />
                {typedError && <p role="alert" className="text-sm text-destructive">{copy.dateInvalid}</p>}
              </form>
              <Calendar mode="single" selected={selected} defaultMonth={selected} weekStartsOn={1}
                locale={calendarLocales[locale as keyof typeof calendarLocales] ?? enUS}
                onSelect={(value) => {
                  setOpen(false);
                  if (value && isoDay(value) !== savedDate) void save(isoDay(value));
                }} />
            </PopoverContent>
          </Popover>
          {savedDate && <Tooltip>
            <TooltipTrigger asChild>
              <Button type="button" size="icon-sm" variant="ghost" aria-label={copy.clearDate} disabled={pending} onClick={() => void save("")}>
                <X />
              </Button>
            </TooltipTrigger>
            <TooltipContent>{copy.clearDate}</TooltipContent>
          </Tooltip>}
        </div>
      </Field>
      {status === "saved" && <StatusNote tone="done">{copy.dateSaved}</StatusNote>}
      {status === "failed" && <Alert variant="destructive"><AlertDescription>{copy.dateError}</AlertDescription></Alert>}
    </div>
  );
}
