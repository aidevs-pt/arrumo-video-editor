"use client";
import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { useLocale } from "@/lib/locale-provider";
import { cn } from "@/lib/utils";
import type { MediaRequest } from "./review-inbox";

const KIND_ORDER = ["clip", "image", "music", "soundEffect", "animation"] as const;

/** Asks before a plan or revision orders more new media than the usual amounts. Nothing is ordered until the creator answers. */
export function MediaRequestDialog({ workspaceId, requests }: { workspaceId: number; requests?: MediaRequest[] }) {
  const { messages: { mediaRequest: copy } } = useLocale();
  const [later, setLater] = useState<number[]>([]);
  const [stopAsking, setStopAsking] = useState(false);
  const [state, setState] = useState<{ id: number; busy: boolean; failed: boolean }>();
  const request = requests?.find((entry) => !later.includes(entry.id));
  const busy = state?.id === request?.id && state?.busy === true;

  async function answer(choice: "all" | "usual") {
    if (!request) return;
    setState({ id: request.id, busy: true, failed: false });
    try {
      await invoke("answer_media_request", { workspaceId, runId: request.run_id, requestId: request.id, answer: choice, stopAsking: choice === "all" && stopAsking });
      setLater((ids) => [...ids, request.id]);
      setStopAsking(false);
      setState(undefined);
    } catch {
      setState({ id: request.id, busy: false, failed: true });
    }
  }

  const kinds = request ? KIND_ORDER.filter((kind) => (request.kinds[kind] ?? 0) > 0) : [];
  return (
    <AlertDialog open={request !== undefined} onOpenChange={(open) => { if (!open && request && !busy) setLater((ids) => [...ids, request.id]); }}>
      <AlertDialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto data-[size=default]:max-w-[calc(100vw-2rem)] data-[size=default]:sm:max-w-xl">
        <AlertDialogHeader>
          <AlertDialogTitle>{copy.title}</AlertDialogTitle>
          <AlertDialogDescription>
            {request && copy.description
              .replace("{title}", request.title || copy.untitled)
              .replace("{pieces}", String(request.pieces)).replace("{clips}", String(request.clips))
              .replace("{usualPieces}", String(request.usual_pieces)).replace("{usualClips}", String(request.usual_clips))}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {kinds.length > 0 && <dl className="grid grid-cols-[1fr_auto] gap-x-6 gap-y-1 rounded-lg bg-muted p-3 text-sm">
          {kinds.map((kind) => <div key={kind} className="contents">
            <dt>{copy.kinds[kind]}</dt>
            <dd className="text-end font-semibold tabular-nums">{request?.kinds[kind]}</dd>
          </div>)}
        </dl>}
        <div className="flex items-start gap-2">
          <Checkbox id="media-request-stop-asking" checked={stopAsking} disabled={busy} onCheckedChange={(checked) => setStopAsking(checked === true)} />
          <Label htmlFor="media-request-stop-asking" className="text-sm font-normal leading-snug">{copy.stopAsking}</Label>
        </div>
        {state?.failed && state.id === request?.id && <Alert variant="destructive"><AlertDescription>{copy.failed}</AlertDescription></Alert>}
        {/* Side-by-side buttons share one size; "keep to the usual amount" can't stop the asking, so it hides. */}
        <AlertDialogFooter className={cn("grid grid-cols-1 gap-2 sm:grid-cols-3 sm:justify-normal", stopAsking && "sm:grid-cols-2")}>
          <AlertDialogCancel disabled={busy} className="h-auto min-h-9 w-full whitespace-normal">{copy.later}</AlertDialogCancel>
          {!stopAsking && <Button variant="outline" className="h-auto min-h-9 w-full whitespace-normal" disabled={busy} onClick={() => void answer("usual")}>{copy.keepUsual}</Button>}
          <Button className="h-auto min-h-9 w-full whitespace-normal" disabled={busy} onClick={() => void answer("all")}>{copy.makeAll}</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
