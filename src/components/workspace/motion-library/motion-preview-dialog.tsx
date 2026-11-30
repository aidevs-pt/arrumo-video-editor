import { invoke } from "@tauri-apps/api/core";
import { StatusNote } from "@/components/ui/status-note";
import { CodecHint } from "@/components/workspace/media/codec-hint";
import { Play } from "lucide-react";
import { useEffect, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { IconAction } from "@/components/workspace/icon-action";
import { useLocale } from "@/lib/locale-provider";

type Preview = { video_url: string; sound_url: string | null };

/** A library item, one of its earlier versions, or an item a run's Assets stage proposes for review. */
type Source = { profileId: number | null; itemId: number } | { itemId: number; version: number }
  | { runId: number; resultId: number; index: number } | { runId: number; resultId: number; planIndex: number };

export function MotionPreviewDialog({ workspaceId, title, compact = false, ...source }: Source & {
  workspaceId: number;
  title: string;
  /** An icon button, for rows of versions. */
  compact?: boolean;
}) {
  const request = "planIndex" in source
    ? ["preview_run_plan_use", { workspaceId, runId: source.runId, resultId: source.resultId, index: source.planIndex }] as const
    : "version" in source
    ? ["preview_motion_library_version", { workspaceId, itemId: source.itemId, version: source.version }] as const
    : "itemId" in source
    ? ["preview_motion_library_item", { workspaceId, profileId: source.profileId, itemId: source.itemId }] as const
    : ["preview_run_motion_item", { workspaceId, runId: source.runId, resultId: source.resultId, index: source.index }] as const;
  const requestKey = JSON.stringify(request);
  const { messages } = useLocale();
  const copy = messages.motionLibrary;
  const [open, setOpen] = useState(false);
  const [preview, setPreview] = useState<Preview>();
  const [videoError, setVideoError] = useState(false);
  const [soundError, setSoundError] = useState(false);

  useEffect(() => {
    if (!open) return;
    let active = true;
    const [command, args] = JSON.parse(requestKey) as [string, Record<string, unknown>];
    invoke<Preview>(command, args).then(
      (value) => { if (active) setPreview(value); },
      () => { if (active) setVideoError(true); },
    );
    return () => { active = false; };
  }, [open, requestKey]);

  return (
    <Dialog open={open} onOpenChange={(next) => {
      setPreview(undefined);
      setVideoError(false);
      setSoundError(false);
      setOpen(next);
    }}>
      <DialogTrigger asChild>
        {compact ? <IconAction label={`${copy.playPreview} · ${title}`} variant="ghost"><Play /></IconAction>
          : <Button type="button" size="sm" variant="outline" aria-label={`${copy.playPreview} · ${title}`}>
            <Play data-icon="inline-start" />{copy.playPreview}
          </Button>}
      </DialogTrigger>
      <DialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle className="wrap-anywhere pe-6">{title}</DialogTitle>
          <DialogDescription>{copy.previewDescription}</DialogDescription>
        </DialogHeader>
        {videoError ? <Alert variant="destructive"><AlertDescription>{copy.previewError}<CodecHint /></AlertDescription></Alert>
          : preview ? <video aria-label={copy.video} src={preview.video_url} controls loop playsInline preload="metadata"
              className="aspect-video max-h-[55dvh] w-full rounded-md bg-black" onError={() => setVideoError(true)} />
            : <StatusNote>{copy.loadingPreview}</StatusNote>}
        {preview?.sound_url && <div className="flex flex-col gap-2">
          <p className="font-medium">{copy.audio}</p>
          {soundError ? <Alert variant="destructive"><AlertDescription>{copy.soundPreviewError}</AlertDescription></Alert>
            : <audio aria-label={copy.audio} src={preview.sound_url} controls preload="none" className="w-full"
                onError={() => setSoundError(true)} />}
        </div>}
      </DialogContent>
    </Dialog>
  );
}
