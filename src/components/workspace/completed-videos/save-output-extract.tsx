import { invoke } from "@tauri-apps/api/core";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { StatusNote } from "@/components/ui/status-note";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { useLocale } from "@/lib/locale-provider";

const GIF_LONGEST = 15;
const GIF_WIDTHS = [240, 480, 720] as const;

type Extract = { kind: "audio" } | { kind: "gif"; start: number; end: number; width: number };

/** Saves the selected output's sound alone, or a stretch of it as a GIF. The page starts either
 * from its actions menu, and shows `dialog` and `status` where it likes. */
export function useOutputExtract({ workspaceId, runId, formatId, seconds }: {
  workspaceId: number;
  runId: number;
  formatId: number;
  seconds: number;
}) {
  const { locale, messages: { completedVideo: copy } } = useLocale();
  const [pending, setPending] = useState<Extract["kind"]>();
  const [saved, setSaved] = useState<Extract["kind"]>();
  const [error, setError] = useState(false);
  const [open, setOpen] = useState(false);
  const [start, setStart] = useState("0");
  const [end, setEnd] = useState(String(Math.min(5, Math.floor(seconds * 10) / 10)));
  const [width, setWidth] = useState<string>("480");
  const [forFormat, setForFormat] = useState(formatId);
  if (forFormat !== formatId) {
    setForFormat(formatId);
    setSaved(undefined);
    setError(false);
    setOpen(false);
    setStart("0");
    setEnd(String(Math.min(5, Math.floor(seconds * 10) / 10)));
  }
  const number = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  const from = Number(start.replace(",", "."));
  const to = Number(end.replace(",", "."));
  const valid = Number.isFinite(from) && Number.isFinite(to) && from >= 0 && to > from
    && to - from <= GIF_LONGEST && to <= seconds + 0.05;

  async function save(extract: Extract) {
    if (pending) return;
    setPending(extract.kind);
    setSaved(undefined);
    setError(false);
    try {
      if (await invoke<boolean>("export_output_extract", { workspaceId, runId, formatId, extract })) {
        setSaved(extract.kind);
        setOpen(false);
      }
    } catch {
      setError(true);
    } finally {
      setPending(undefined);
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (valid) void save({ kind: "gif", start: from, end: to, width: Number(width) });
  }

  const status = <>
    {error && !open && <Alert variant="destructive"><AlertDescription>{copy.extractError}</AlertDescription></Alert>}
    {pending === "audio" && <StatusNote>{copy.savingExtract}</StatusNote>}
    {saved && <StatusNote tone="done">{saved === "audio" ? copy.soundSaved : copy.gifSaved}</StatusNote>}
  </>;

  const dialog = (
    <Dialog open={open} onOpenChange={(next) => { if (!pending) setOpen(next); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{copy.gifTitle}</DialogTitle>
          <DialogDescription>{copy.gifDescription}</DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="flex flex-col gap-4">
          <FieldGroup>
            <div className="grid grid-cols-2 gap-3">
              <Field>
                <FieldLabel htmlFor="gif-start">{copy.gifStart}</FieldLabel>
                <Input id="gif-start" inputMode="decimal" value={start} aria-invalid={!valid} onChange={(event) => setStart(event.target.value)} />
              </Field>
              <Field>
                <FieldLabel htmlFor="gif-end">{copy.gifEnd}</FieldLabel>
                <Input id="gif-end" inputMode="decimal" value={end} aria-invalid={!valid} onChange={(event) => setEnd(event.target.value)} />
              </Field>
            </div>
            <FieldDescription className={valid ? undefined : "text-destructive"}>
              {copy.gifRange.replace("{seconds}", number.format(seconds))}
            </FieldDescription>
            <Field>
              <FieldLabel>{copy.gifWidth}</FieldLabel>
              <ToggleGroup type="single" variant="outline" value={width} onValueChange={(value) => { if (value) setWidth(value); }}
                aria-label={copy.gifWidth}>
                {GIF_WIDTHS.map((option) => <ToggleGroupItem key={option} value={String(option)}>{option} px</ToggleGroupItem>)}
              </ToggleGroup>
            </Field>
          </FieldGroup>
          {error && <Alert variant="destructive"><AlertDescription>{copy.extractError}</AlertDescription></Alert>}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={Boolean(pending)} onClick={() => setOpen(false)}>{copy.cancel}</Button>
            <Button type="submit" disabled={!valid || Boolean(pending)}>{pending === "gif" ? copy.savingExtract : copy.gifSave}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );

  return {
    pending,
    saveSound: () => void save({ kind: "audio" }),
    openGif: () => { setError(false); setSaved(undefined); setOpen(true); },
    dialog,
    status,
  };
}
