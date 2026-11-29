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
          <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger asChild>
              <Button id={id} type="button" variant="outline" size="sm" disabled={pending}
                className="w-fit justify-start font-semibold tabular-nums">
                <CalendarDays data-icon="inline-start" className="text-muted-foreground" />
                <span className={selected ? undefined : "font-normal text-muted-foreground"}>{label}</span>
              </Button>
            </PopoverTrigger>
            <PopoverContent className="w-auto p-0" align="start">
              {/* Typing commits on Enter only: the native field reports partial years such as 0202 while typing. */}
              <div className="border-b p-3">
                <Input type="date" aria-label={copy.typeDate} title={copy.typeDate} defaultValue={savedDate} className="tabular-nums [&::-webkit-calendar-picker-indicator]:hidden"
                  onKeyDown={(event) => {
                    const value = event.currentTarget.value;
                    if (event.key !== "Enter" || !/^\d{4}-\d{2}-\d{2}$/.test(value) || Number(value.slice(0, 4)) < 2000) return;
                    event.preventDefault();
                    setOpen(false);
                    if (value !== savedDate) void save(value);
                  }} />
              </div>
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
