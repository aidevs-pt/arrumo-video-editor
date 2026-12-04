"use client";

import { StatusNote } from "@/components/ui/status-note";
import { ActionSheet, PlacedPluginActions, usePlacedActionLabel, usePlacedActions } from "@/components/workspace/plugins/placed-actions";
import type { InstalledAction } from "@/components/workspace/plugins/action-form";
import { ItemContextMenu } from "@/components/workspace/item-context-menu";
import { completedSubtitleTracks } from "./completed-subtitle-tracks";
import { PluginSurfaces } from "@/components/workspace/plugins/plugin-surfaces";
import { invoke } from "@tauri-apps/api/core";
import { Archive, Captions, CheckCircle2, ChevronDown, ChevronRight, ClipboardList, Download, Ellipsis, Film, FileText, Image, Music, Puzzle } from "lucide-react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@/components/ui/empty";
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { IconAction } from "@/components/workspace/icon-action";
import { BackLink, BackRow, PageHeader, pageTitleClass } from "@/components/workspace/layout";
import { cn } from "@/lib/utils";
import { useLocale } from "@/lib/locale-provider";
import { ConfirmTitleDelete } from "../confirm-title-delete";
import { completedVideoHref, workspaceHref, type CompletedFile } from "../home/workspace-links";
import { useStudioTrail } from "../home/studio-trail";
import { RunMotionResults, type MotionStageResult } from "../motion-library/run-motion-results";
import type { Stage } from "../generation/generation-plan";
import { AttachCompletedMedia } from "./attach-completed-media";
import { ImportVideoVariant } from "./import-video-variant";
import { DetachCompletedMedia } from "./detach-completed-media";
import { OutputDateField } from "./output-date-field";
import { useOutputExtract } from "./save-output-extract";
import { SupplementalMediaPreview, type SupplementalMedia } from "./supplemental-media-preview";
import { CompletedOutputPreview } from "./completed-output-preview";
import { CompletedVideoFeedback, type FeedbackResult, type VideoFeedback } from "./completed-video-feedback";
import { CompletedVideoReplay } from "./completed-video-replay";
import { ProfileSwatch } from "@/components/workspace/profile-swatch";

type Output = {
  format_id: number;
  video: string;
  /** Null when the video was delivered without subtitles. */
  subtitles: string | null;
  duration_seconds: number;
  subtitle_cues: number;
};
type Format = { id: number; name: string; width: number; height: number };
type Activity = {
  state: "queued" | "running" | "paused" | "failed" | "completed" | "cancelled";
  kind: "submitted" | "claimed" | "resumed" | "transition";
  attempt: number;
  created_at: number;
  detail: string | null;
};
type TextOutput = { kind: "title" | "description" | "tags"; format_id: number | null; text: string };

type CompletedVideo = {
  run: {
    id: number;
    snapshot: {
      draft: { title: string; source_ids?: number[] };
      profile?: { name: string; color?: string | null } | null;
      formats?: { format: Format; delivery?: { supplemental?: { burned_captions?: boolean } } }[];
    };
  };
  plan: { steps: { stage: Stage; review_required: boolean }[] };
  production: { stage_index: number; results: (FeedbackResult & MotionStageResult)[] };
  activity: Activity[];
  feedback: VideoFeedback[];
  title: string;
  delivery: { verified_outputs: Output[] };
  supplemental_text: TextOutput[];
  supplemental_media: SupplementalMedia[];
  output_dates: Record<number, string>;
  footage_removed?: boolean;
};

export function CompletedVideoDetail({ workspaceId, runId, initialFormatId, file }: { workspaceId: number; runId: number; initialFormatId: number; file?: CompletedFile }) {
  const { messages: { completedVideo: copy, queue, studio } } = useLocale();
  const [video, setVideo] = useState<CompletedVideo>();
  const [loadError, setLoadError] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let active = true;
    invoke<CompletedVideo>("get_completed_video", { workspaceId, runId }).then(
      (result) => {
        if (!active) return;
        setVideo(result);
        void invoke("read_completion_notification", { workspaceId, runId }).catch(() => {
          // A failed acknowledgement leaves the notification unread.
        });
      },
      () => { if (active) setLoadError(true); },
    );
    return () => { active = false; };
  }, [attempt, runId, workspaceId]);

  if (!video) {
    return (
      <>
        <BackLink href={workspaceHref("videos", workspaceId)}>{studio.videos}</BackLink>
        <PageHeader title={copy.details} />
        {loadError ? (
          <Alert variant="destructive">
            <AlertDescription>{copy.loadError}</AlertDescription>
            <Button variant="outline" onClick={() => {
                setLoadError(false);
                setAttempt((current) => current + 1);
              }}>{queue.retry}</Button>
          </Alert>
        ) : (
          <div className="flex flex-col gap-4" role="status" aria-label={copy.loading}>
            <Skeleton className="h-8 w-56 max-w-full" />
            <Skeleton className="aspect-video w-full rounded-xl" />
          </div>
        )}
      </>
    );
  }
  return <CompletedVideoContent workspaceId={workspaceId} video={video} initialFormatId={initialFormatId} file={file}
    onAttach={() => setAttempt((current) => current + 1)}
    onDetach={(id) => setVideo((current) => current && ({
      ...current,
      supplemental_media: current.supplemental_media.filter((item) => item.attachment_id !== id),
    }))} />;
}

function CompletedVideoContent({ workspaceId, video, initialFormatId, file, onAttach, onDetach }: { workspaceId: number; video: CompletedVideo; initialFormatId: number; file?: CompletedFile; onAttach: () => void; onDetach: (id: number) => void }) {
  const { locale, messages: { completedVideo: copy, queue, studio, subtitleRevisions } } = useLocale();
  const router = useRouter();
  const { id: runId, snapshot } = video.run;
  const [savedTitle, setSavedTitle] = useState(video.title);
  const [title, setTitle] = useState(video.title);
  const [action, setAction] = useState<"rename" | "export" | "captioned">();
  const [error, setError] = useState<"renameError" | "exportError" | "captionedError">();
  const [notice, setNotice] = useState<"saved" | "exported" | "captionedSaved">();
  const [outputDates, setOutputDates] = useState(video.output_dates);
  const finished = [...video.activity].reverse().find((entry) => entry.state === "completed");
  const completedAt = finished ? new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(new Date(finished.created_at * 1000)) : null;
  const crumbOutput = video.delivery.verified_outputs.find((output) => output.format_id === initialFormatId) ?? video.delivery.verified_outputs[0];
  const [formatId, setFormatId] = useState(video.delivery.verified_outputs.find((output) => output.format_id === initialFormatId)?.format_id
    ?? video.delivery.verified_outputs[0]?.format_id);
  const selected = video.delivery.verified_outputs.find((output) => output.format_id === formatId);
  const formats = snapshot.formats ?? [];
  const format = formats.find(({ format }) => format.id === formatId)?.format;
  const burnsCaptions = formats.find(({ format }) => format.id === formatId)?.delivery?.supplemental?.burned_captions === true;
  const extract = useOutputExtract({ workspaceId, runId, formatId: selected?.format_id ?? 0, seconds: selected?.duration_seconds ?? 0 });
  const busy = Boolean(action) || Boolean(extract.pending);
  const outputName = (output: Output) => formats.find(({ format }) => format.id === output.format_id)?.format.name ?? output.video;

  const placed = usePlacedActions(workspaceId, "completed-video");
  const actionLabel = usePlacedActionLabel();
  const [placedOpen, setPlacedOpen] = useState<InstalledAction>();
  const trackContext = { subtitleTracks: () => completedSubtitleTracks(workspaceId, runId, locale, subtitleRevisions.primary) };

  async function rename(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (action || !title.trim() || title.trim() === savedTitle) return;
    setAction("rename");
    setError(undefined);
    setNotice(undefined);
    try {
      const saved = await invoke<string>("rename_completed_video", { workspaceId, runId, title });
      setSavedTitle(saved);
      setTitle(saved);
      setNotice("saved");
    } catch {
      setError("renameError");
    } finally {
      setAction(undefined);
    }
  }

  async function exportZip() {
    if (action) return;
    setAction("export");
    setError(undefined);
    setNotice(undefined);
    try {
      if (await invoke<boolean>("export_completed_video", { workspaceId, runId })) setNotice("exported");
    } catch {
      setError("exportError");
    } finally {
      setAction(undefined);
    }
  }

  async function saveCaptioned(id: number) {
    if (action) return;
    setAction("captioned");
    setError(undefined);
    setNotice(undefined);
    try {
      if (await invoke<boolean>("export_captioned_output", { workspaceId, runId, formatId: id })) setNotice("captionedSaved");
    } catch {
      setError("captionedError");
    } finally {
      setAction(undefined);
    }
  }

  const textOutputs = video.supplemental_text;
  const mediaOutputs = video.supplemental_media;
  const mediaIndex = file?.startsWith("media-") ? Number(file.slice(6)) - 1 : undefined;
  const attachmentId = file?.startsWith("attachment-") ? Number(file.slice(11)) : undefined;
  const mediaOutput = attachmentId !== undefined
    ? mediaOutputs.find((item) => item.attachment_id === attachmentId)
    : mediaIndex === undefined ? undefined : mediaOutputs.filter((item) => item.attachment_id === undefined)[mediaIndex];
  const mediaLinks = mediaOutputs.map((item, index) => {
    const Icon = item.kind === "image" ? Image : item.kind === "audio" ? Music : Film;
    const mediaFile: CompletedFile = item.attachment_id !== undefined
      ? `attachment-${item.attachment_id}` : `media-${index + 1}`;
    const current = file === mediaFile;
    return <FileRow key={mediaFile} href={completedVideoHref(workspaceId, runId, selected?.format_id, mediaFile)}
      current={current} icon={Icon} name={item.name} />;
  });
  const textIndex = file?.startsWith("text-") ? Number(file.slice(5)) - 1 : undefined;
  const textOutput = textIndex === undefined ? undefined : textOutputs[textIndex];
  const textFilename = (item: TextOutput, index: number) => `supplemental-${item.kind}-${index + 1}.txt`;
  // Numbered within each kind ("Title 2", "Description 1"), and not at all when a kind has one file.
  const textName = (item: TextOutput, index: number) => {
    const same = textOutputs.filter((other) => other.kind === item.kind);
    const label = copy[`supplemental_${item.kind}`];
    return same.length > 1 ? `${label} ${textOutputs.slice(0, index + 1).filter((other) => other.kind === item.kind).length}` : label;
  };
  const textLinks = textOutputs.map((item, index) => (
    <FileRow key={index} href={completedVideoHref(workspaceId, runId, selected?.format_id, `text-${index + 1}`)}
      current={textIndex === index} icon={FileText} name={textName(item, index)} />
  ));
  const fileCrumb = file === "subtitles" ? crumbOutput?.subtitles ?? copy.subtitleText
    : mediaOutput?.name ?? (textOutput && textIndex !== undefined ? textFilename(textOutput, textIndex) : undefined);
  useStudioTrail([
    { label: studio.videos, href: workspaceHref("videos", workspaceId) },
    { label: savedTitle, href: fileCrumb ? completedVideoHref(workspaceId, runId, crumbOutput?.format_id) : undefined },
    ...(fileCrumb ? [{ label: fileCrumb }] : []),
  ]);
  const backToVideo = <BackLink href={completedVideoHref(workspaceId, runId, selected?.format_id)}>{savedTitle}</BackLink>;
  if (textIndex !== undefined || mediaIndex !== undefined || attachmentId !== undefined) {
    const outputFormat = formats.find(({ format }) => format.id === (mediaOutput?.format_id ?? textOutput?.format_id))?.format;
    const filename = mediaOutput?.name ?? (textOutput && textIndex !== undefined ? textFilename(textOutput, textIndex) : copy.otherFiles);
    return <>
      <BackRow back={backToVideo}>
        {attachmentId !== undefined && mediaOutput && <DetachCompletedMedia key={attachmentId}
          workspaceId={workspaceId} runId={runId} attachmentId={attachmentId} name={mediaOutput.name}
          onDetached={() => {
            onDetach(attachmentId);
            router.replace(completedVideoHref(workspaceId, runId, selected?.format_id));
          }} />}
      </BackRow>
      {/* Text files read by what they are ("Title 2"); the file name stays as the caption. */}
      <PageHeader title={<span className="hyphens-none wrap-anywhere">{textOutput && textIndex !== undefined ? textName(textOutput, textIndex) : filename}</span>}
        description={<>{savedTitle}{outputFormat && `, ${outputFormat.name}`}{textOutput && <span className="mt-1 block text-sm">{filename}</span>}</>} />
      {mediaOutput ? <SupplementalMediaPreview key={file}
        workspaceId={workspaceId} runId={runId} index={mediaIndex} media={mediaOutput} />
        : textOutput ? <article className="w-full max-w-3xl whitespace-pre-wrap wrap-anywhere rounded-xl border bg-card p-5">
        {textOutput.text}
      </article> : <Alert variant="destructive"><AlertDescription>{copy.loadError}</AlertDescription></Alert>}
      <section className="mt-8 border-t pt-4">
        <h2 className="mb-2 group-title">{copy.otherFiles}</h2>
        <ul className="grid gap-x-6 sm:grid-cols-2">{textLinks}{mediaLinks}</ul>
      </section>
    </>;
  }

  if (file === "subtitles" && selected) {
    return <>
      {backToVideo}
      <PageHeader title={<span className="hyphens-none">{selected.subtitles ?? copy.subtitleText}</span>}
        description={copy.subtitlesIntro.replace("{video}", savedTitle).replace("{output}", outputName(selected))} />
      <CompletedOutputPreview key={selected.format_id} workspaceId={workspaceId} runId={runId}
        formatId={selected.format_id} label={outputName(selected)} subtitleName={selected.subtitles ?? `${selected.format_id}.srt`} showTranscript />
      <section className="mt-6 border-t pt-4">
        <h2 className="mb-2 group-title">{copy.otherFiles}</h2>
        <ul className="grid gap-x-6 sm:grid-cols-2">
          {video.delivery.verified_outputs.map((output) => (
            <FileRow key={`video-${output.format_id}`} href={completedVideoHref(workspaceId, runId, output.format_id)}
              current={false} icon={Film} name={output.video} />
          ))}
          {video.delivery.verified_outputs.filter((output) => output.format_id !== selected.format_id && output.subtitles).map((output) => (
            <FileRow key={`subtitles-${output.format_id}`} href={completedVideoHref(workspaceId, runId, output.format_id, "subtitles")}
              current={false} icon={Captions} name={output.subtitles ?? ""} />
          ))}
          {textLinks}{mediaLinks}
        </ul>
        <Button variant="outline" className="mt-4" disabled={Boolean(action)} onClick={() => void exportZip()}>
          <Archive data-icon="inline-start" />{action === "export" ? copy.exporting : copy.exportZip}
        </Button>
        {error === "exportError" && <Alert className="mt-3" variant="destructive"><AlertDescription>{copy[error]}</AlertDescription></Alert>}
        {notice === "exported" && <StatusNote tone="done" className="mt-3">{copy[notice]}</StatusNote>}
      </section>
    </>;
  }

  return (
    <>
      <BackRow back={<BackLink href={workspaceHref("videos", workspaceId)}>{studio.videos}</BackLink>}>
        <Button disabled={Boolean(action)} onClick={() => void exportZip()}>
          <Archive data-icon="inline-start" />{action === "export" ? copy.exporting : copy.exportZip}
        </Button>
        {selected && <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <IconAction label={copy.moreActions} disabled={busy}><Ellipsis /></IconAction>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-auto">
            <DropdownMenuItem onSelect={extract.saveSound}><Music />{copy.saveSound}</DropdownMenuItem>
            <DropdownMenuItem onSelect={extract.openGif}><Image />{copy.saveGif}</DropdownMenuItem>
            {burnsCaptions && <DropdownMenuItem onSelect={() => void saveCaptioned(selected.format_id)}><Download />{copy.saveCaptioned}</DropdownMenuItem>}
          </DropdownMenuContent>
        </DropdownMenu>}
        <ConfirmTitleDelete title={savedTitle} disabled={Boolean(action)} copy={copy}
          onConfirm={(confirmedTitle) => invoke<boolean>("delete_completed_video", {
            workspaceId, runId, confirmedTitle,
          })}
          onDelete={() => router.replace(workspaceHref("videos", workspaceId))} />
      </BackRow>
      <div className="mb-4 border-b pb-4">
        <div className="flex min-w-0 flex-col gap-2">
          <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm font-semibold">
            {snapshot.profile && <span className="flex items-center gap-2">
              <ProfileSwatch color={snapshot.profile.color} />
              {snapshot.profile.name}
            </span>}
            <span className="flex items-center gap-1.5 text-approval">
              <CheckCircle2 className="size-4" aria-hidden="true" />
              {completedAt ? copy.completedAt.replace("{date}", completedAt) : queue.completed}
            </span>
          </p>
          <h1 className={cn(pageTitleClass(), "max-w-[40ch] text-balance")}>{savedTitle}</h1>
        </div>
      </div>
      {error === "exportError" && <Alert variant="destructive" className="mb-4"><AlertDescription>{copy[error]}</AlertDescription></Alert>}
      {notice === "exported" && <StatusNote tone="done" className="mb-4">{copy[notice]}</StatusNote>}
      {action === "captioned" && <StatusNote className="mb-4">{copy.savingCaptionedHint}</StatusNote>}
      {error === "captionedError" && <Alert variant="destructive" className="mb-4"><AlertDescription>{copy[error]}</AlertDescription></Alert>}
      {notice === "captionedSaved" && <StatusNote tone="done" className="mb-4">{copy[notice]}</StatusNote>}
      <div className="mb-4 flex flex-col gap-2 empty:hidden">{extract.status}</div>
      {extract.dialog}
      <div className="@container">
          {selected ? (
            <div className="grid items-start gap-5 @3xl:grid-cols-[minmax(0,1fr)_13rem]">
              <ItemContextMenu label={savedTitle} items={[
                { label: copy.subtitleText, icon: Captions, href: completedVideoHref(workspaceId, runId, selected.format_id, "subtitles") },
                { label: copy.exportZip, icon: Archive, disabled: Boolean(action), onSelect: () => void exportZip() },
                ...placed.map((entry, index) => ({ label: actionLabel(entry), icon: Puzzle, group: index === 0, onSelect: () => setPlacedOpen(entry) })),
              ]}>
                <div className="min-w-0">
                  <CompletedOutputPreview key={selected.format_id} workspaceId={workspaceId} runId={runId}
                    formatId={selected.format_id} label={outputName(selected)} />
                </div>
              </ItemContextMenu>
              <Card>
                <CardHeader><CardTitle>{copy.outputFormat}</CardTitle></CardHeader>
                <CardContent className="flex flex-col gap-3">
                  {video.delivery.verified_outputs.length > 1 && (
                    <Select value={String(selected.format_id)} onValueChange={(value) => setFormatId(Number(value))}>
                      <SelectTrigger aria-label={copy.outputFormat} className="w-full"><SelectValue /></SelectTrigger>
                      <SelectContent><SelectGroup>
                        {video.delivery.verified_outputs.map((output) => (
                          <SelectItem key={output.format_id} value={String(output.format_id)}>{outputName(output)}</SelectItem>
                        ))}
                      </SelectGroup></SelectContent>
                    </Select>
                  )}
                  {video.delivery.verified_outputs.length === 1 && <p className="font-medium">{outputName(selected)}</p>}
                  <Separator />
                  <dl className="grid gap-2 text-sm">
                    {format && <Metadata name={copy.resolution} value={`${format.width} × ${format.height}`} />}
                    <Metadata name={copy.duration} value={new Intl.NumberFormat(locale, {
                      style: "unit", unit: "second", maximumFractionDigits: 1,
                    }).format(selected.duration_seconds)} />
                    <Metadata name={copy.videoFile} value={selected.video} />
                    <Metadata name={copy.subtitleFile} value={selected.subtitles ?? copy.noSubtitleFile} />
                  </dl>
                  <Button asChild size="sm" variant="outline">
                    <Link href={completedVideoHref(workspaceId, runId, selected.format_id, "subtitles")}>
                      <Captions data-icon="inline-start" />{selected.subtitles ? copy.subtitleText : copy.addSubtitles}
                    </Link>
                  </Button>
                  <Separator />
                  <OutputDateField key={selected.format_id} workspaceId={workspaceId} runId={runId}
                    formatId={selected.format_id} savedDate={outputDates[selected.format_id] ?? ""}
                    onSaved={(date) => setOutputDates((current) => ({ ...current, [selected.format_id]: date }))} />
                </CardContent>
              </Card>
            </div>
          ) : (
            <Empty><EmptyHeader><EmptyTitle>{copy.noOutputs}</EmptyTitle><EmptyDescription>{copy.previewError}</EmptyDescription></EmptyHeader></Empty>
          )}
          {(selected || textLinks.length > 0 || mediaLinks.length > 0) && <section className="mt-6 border-t pt-4">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <h2 className="group-title">{copy.otherFiles}</h2>
              {selected && <div className="flex flex-wrap items-start gap-2">
                <AttachCompletedMedia key={selected.format_id} workspaceId={workspaceId} runId={runId}
                  formatId={selected.format_id} formatName={outputName(selected)} onAttached={onAttach}
                  attached={mediaOutputs.filter((item) => item.format_id === selected.format_id).map((item) => item.asset_id)} />
                <ImportVideoVariant key={`import-${selected.format_id}`} workspaceId={workspaceId} runId={runId}
                  formatId={selected.format_id} onImported={onAttach} />
              </div>}
            </div>
            {(textLinks.length > 0 || mediaLinks.length > 0) && <ul className="grid gap-x-6 @2xl:grid-cols-2">{textLinks}{mediaLinks}</ul>}
          </section>}
          <PlacedPluginActions className="mt-6" workspaceId={workspaceId} placement="completed-video" context={trackContext} />
          <ActionSheet workspaceId={workspaceId} entry={placedOpen} context={trackContext} onClose={() => setPlacedOpen(undefined)} />
      </div>
      <div className="mt-10 grid items-start gap-10 lg:grid-cols-[minmax(0,1fr)_20rem]">
        <section aria-labelledby="completed-story" className="flex min-w-0 flex-col gap-5">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 id="completed-story" className="section-title">{copy.story}</h2>
            <p className="text-sm text-muted-foreground">{copy.storyHint}</p>
          </div>
          <CompletedVideoFeedback workspaceId={workspaceId} runId={runId} initialFeedback={video.feedback}
            results={video.production.results} stages={video.plan.steps} />
          <RunMotionResults workspaceId={workspaceId} runId={runId} results={video.production.results}
            steps={video.plan.steps} stageIndex={video.production.stage_index} />
          <Collapsible>
            <CollapsibleTrigger asChild>
              <Button type="button" variant="ghost" size="sm" className="group self-start">
                <ClipboardList data-icon="inline-start" />{queue.activity}<ChevronDown data-icon="inline-end" className="group-data-[state=open]:rotate-180" />
              </Button>
            </CollapsibleTrigger>
            <CollapsibleContent className="mt-2"><CompletedVideoActivity events={video.activity} /></CollapsibleContent>
          </Collapsible>
        </section>
        <aside aria-labelledby="completed-settings" className="flex min-w-0 flex-col gap-5">
          <h2 id="completed-settings" className="section-title">{copy.settingsUsed}</h2>
          <Card>
            <CardHeader><CardTitle>{copy.replaySettings}</CardTitle></CardHeader>
            <CardContent><CompletedVideoReplay workspaceId={workspaceId} runId={runId} footageRemoved={video.footage_removed} /></CardContent>
          </Card>

          <Card>
            <CardHeader><CardTitle>{copy.detailsTab}</CardTitle></CardHeader>
            <CardContent className="flex flex-col gap-4">
              <dl className="grid gap-2">
                <Metadata name={copy.sourceTitle} value={snapshot.draft.title} />
                {snapshot.profile && <Metadata name={copy.sourceProfile} value={snapshot.profile.name} />}
                {(snapshot.draft.source_ids?.length ?? 0) > 0 && <Metadata name={copy.sourceClips} value={String(snapshot.draft.source_ids?.length)} />}
              </dl>
              <Separator />
              <form onSubmit={rename}>
                <FieldGroup>
                  <Field>
                    <FieldLabel htmlFor={`completed-title-${runId}`}>{copy.title}</FieldLabel>
                    <div className="flex flex-wrap items-center gap-2">
                      <Input className="min-w-32 flex-1" id={`completed-title-${runId}`} required
                        value={title} onChange={(event) => setTitle(event.target.value)} />
                      <Button type="submit" variant="outline"
                        disabled={Boolean(action) || !title.trim() || title.trim() === savedTitle}>{copy.saveTitle}</Button>
                    </div>
                  </Field>
                  {error === "renameError" && <Alert variant="destructive"><AlertDescription>{copy[error]}</AlertDescription></Alert>}
                  {notice === "saved" && <StatusNote tone="done">{copy[notice]}</StatusNote>}
                </FieldGroup>
              </form>
            </CardContent>
          </Card>
        </aside>
      </div>
      <PluginSurfaces placement="completed_video" workspaceId={workspaceId} />
    </>
  );
}

function Metadata({ name, value }: { name: string; value: string }) {
  return (
    <div className="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
      <dt className="text-muted-foreground">{name}</dt>
      <dd className="min-w-0 font-medium wrap-anywhere tabular-nums">{value}</dd>
    </div>
  );
}

function CompletedVideoActivity({ events }: { events: Activity[] }) {
  const { locale, messages: { completedVideo: copy, queue } } = useLocale();
  const dates = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" });
  if (!events.length) {
    return <Empty><EmptyHeader><EmptyTitle>{copy.noActivity}</EmptyTitle></EmptyHeader></Empty>;
  }
  return (
    <ol className="divide-y rounded-xl border bg-card px-4">
      {events.map((event, index) => {
        const date = new Date(event.created_at * 1000);
        return (
          <li key={index} className="flex flex-wrap items-start justify-between gap-2 py-3">
            <div className="min-w-0">
              <p className="font-medium">{queue[event.kind]} <span className="text-muted-foreground">· {queue[event.state]}</span></p>
              {event.detail && <p className="mt-1 text-muted-foreground wrap-anywhere whitespace-pre-wrap">{event.detail}</p>}
            </div>
            <time className="text-xs text-muted-foreground tabular-nums" dateTime={date.toISOString()}>{dates.format(date)}</time>
          </li>
        );
      })}
    </ol>
  );
}

/** One file of a finished video in the hairline list: its icon and name, opening the file viewer. */
function FileRow({ href, current, icon: Icon, name }: { href: string; current: boolean; icon: typeof FileText; name: string }) {
  return <li className="border-b">
    <Link href={href} aria-current={current ? "page" : undefined} title={name}
      className="group/file -mx-2 my-1 flex min-h-10 items-center gap-3 rounded-md px-2 text-sm font-semibold transition-colors duration-(--duration-press) hover:bg-muted focus-visible:outline-2 focus-visible:outline-attention aria-[current=page]:bg-muted">
      <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate">{name}</span>
      <ChevronRight aria-hidden="true" className="size-4 shrink-0 text-muted-foreground transition-transform duration-(--duration-press) group-hover/file:translate-x-0.5 motion-reduce:transition-none" />
    </Link>
  </li>;
}
