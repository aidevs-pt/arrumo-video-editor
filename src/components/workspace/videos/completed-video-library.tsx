"use client";

import { invoke } from "@tauri-apps/api/core";
import { ArrowUpRight, Captions, ChevronRight, Film, Puzzle } from "lucide-react";
import Link from "next/link";
import { useEffect, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty";
import { SearchField } from "@/components/ui/search-field";
import { useWorkspaceCatalog } from "@/components/workspace/home/workspace-router";
import { completedVideoHref, workspaceHref } from "@/components/workspace/home/workspace-links";
import { WorkspaceShell, LoadingShapes } from "@/components/workspace/layout";
import { useLocale } from "@/lib/locale-provider";
import { ItemContextMenu } from "@/components/workspace/item-context-menu";
import type { InstalledAction } from "@/components/workspace/plugins/action-form";
import { ActionSheet, usePlacedActionLabel, usePlacedActions } from "@/components/workspace/plugins/placed-actions";
import { completedSubtitleTracks } from "@/components/workspace/completed-videos/completed-subtitle-tracks";
import { VideoCatalogHeader } from "./video-catalog-header";
import { useViewLayout, ViewLayoutControls, viewListClass } from "@/components/workspace/view-layout";

type Run = {
  id: number;
  state: string;
  display_title: string | null;
  snapshot: { draft: { title: string }; profile?: { name: string } | null; formats?: { format: { name: string } }[] };
};

export function CompletedVideoLibrary() {
  const { workspace } = useWorkspaceCatalog();
  return workspace ? <VideoLibrary key={workspace.id} workspaceId={workspace.id} /> : null;
}

function VideoLibrary({ workspaceId }: { workspaceId: number }) {
  const { locale, messages } = useLocale();
  const copy = messages.studio;
  const [runs, setRuns] = useState<Run[]>();
  const [failed, setFailed] = useState(false);
  const [load, setLoad] = useState(0);
  const [search, setSearch] = useState("");
  const view = useViewLayout("finished");
  const actions = usePlacedActions(workspaceId, "completed-video");
  const actionLabel = usePlacedActionLabel();
  const [action, setAction] = useState<{ entry: InstalledAction; runId: number }>();
  const normalized = search.trim().toLocaleLowerCase(locale);
  const filtered = runs?.filter((run) => title(run).toLocaleLowerCase(locale).includes(normalized));

  useEffect(() => {
    let active = true;
    invoke<Run[]>("list_generation_runs", { workspaceId }).then(
      (results) => {
        if (!active) return;
        setRuns(results.filter((run) => run.state === "completed").reverse());
        setFailed(false);
      },
      () => { if (active) setFailed(true); },
    );
    return () => { active = false; };
  }, [load, workspaceId]);

  return (
    <WorkspaceShell>
      <VideoCatalogHeader workspaceId={workspaceId} active="videos" count={runs?.length} />
      {failed ? (
        <Alert variant="destructive">
          <AlertDescription>{messages.queue.loadError}</AlertDescription>
          <Button variant="outline" onClick={() => { setFailed(false); setLoad((value) => value + 1); }}>
            {messages.queue.retry}
          </Button>
        </Alert>
      ) : !runs || !filtered ? (
        <LoadingShapes label={messages.queue.loading} shape="rows" />
      ) : runs.length === 0 ? (
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon"><Film /></EmptyMedia>
            <EmptyTitle>{copy.noCompleted}</EmptyTitle>
            <EmptyDescription>{copy.completedHint}</EmptyDescription>
          </EmptyHeader>
          <Button asChild variant="outline">
            <Link href={workspaceHref("generations", workspaceId)}>{messages.queue.title}</Link>
          </Button>
        </Empty>
      ) : (
        <div className="flex flex-col gap-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <SearchField value={search} onChange={setSearch} label={copy.searchCompleted} className="w-full max-w-xs" />
            <ViewLayoutControls layout={view.layout} size={view.size} onLayout={view.setLayout} onSize={view.setSize} />
          </div>
          <ul className={viewListClass} {...view.listProps} aria-label={copy.completedVideos}>
            {filtered.map((run) => (
              <ItemContextMenu key={run.id} label={title(run)} items={[
                { label: messages.completedVideo.details, icon: ArrowUpRight, href: completedVideoHref(workspaceId, run.id) },
                { label: messages.completedVideo.subtitleText, icon: Captions, href: completedVideoHref(workspaceId, run.id, undefined, "subtitles") },
                ...actions.map((entry, index) => ({ label: actionLabel(entry), icon: Puzzle, group: index === 0, onSelect: () => setAction({ entry, runId: run.id }) })),
              ]}>
              <li>
                <Link className="group flex items-center gap-3 px-1 py-(--row-pad) hover:bg-muted/60 sm:gap-4 group-data-[layout=grid]/view:h-full group-data-[layout=grid]/view:flex-col group-data-[layout=grid]/view:items-stretch group-data-[layout=grid]/view:gap-2 group-data-[layout=grid]/view:rounded-xl group-data-[layout=grid]/view:border group-data-[layout=grid]/view:bg-card group-data-[layout=grid]/view:p-2 group-data-[layout=grid]/view:hover:border-primary group-data-[layout=grid]/view:hover:bg-card"
                  href={completedVideoHref(workspaceId, run.id)}>
                  <VideoPoster workspaceId={workspaceId} runId={run.id} />
                  <span className="flex min-w-0 flex-1 flex-col gap-0.5 group-data-[layout=grid]/view:px-1 group-data-[layout=grid]/view:pb-1">
                    <span className="wrap-anywhere font-semibold">{title(run)}</span>
                    <span className="text-sm text-muted-foreground">{[run.snapshot.profile?.name ?? messages.drafts.noProfile, ...(run.snapshot.formats ?? []).map(({ format }) => format.name)].join(" · ")}</span>
                  </span>
                  <ChevronRight className="me-2 size-4 shrink-0 text-muted-foreground group-hover:text-primary group-data-[layout=grid]/view:hidden" aria-hidden="true" />
                </Link>
              </li>
              </ItemContextMenu>
            ))}
            {filtered.length === 0 && <li className="col-span-full p-4 text-muted-foreground">{copy.noSearchMatches}</li>}
          </ul>
        </div>
      )}
      <ActionSheet workspaceId={workspaceId} entry={action?.entry} onClose={() => setAction(undefined)}
        context={action && { subtitleTracks: () => completedSubtitleTracks(workspaceId, action.runId, locale, messages.subtitleRevisions.primary) }} />
    </WorkspaceShell>
  );
}

function title(run: Run) {
  return run.display_title ?? run.snapshot.draft.title;
}

/** The video's thumbnail or a frame of it, with the film icon while it loads or when there is none. */
function VideoPoster({ workspaceId, runId }: { workspaceId: number; runId: number }) {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    let active = true;
    invoke<string>("completed_video_poster", { workspaceId, runId })
      .then((value) => { if (active) setUrl(value); }, () => {});
    return () => { active = false; };
  }, [workspaceId, runId]);
  return (
    <span className="grid aspect-video w-24 shrink-0 place-items-center overflow-hidden rounded-thumb bg-muted text-muted-foreground sm:w-36 group-data-[layout=grid]/view:w-full" aria-hidden="true">
      {url
        // Managed local still served by the desktop host.
        // eslint-disable-next-line @next/next/no-img-element
        ? <img src={url} alt="" className="size-full object-cover" onError={() => setUrl(undefined)} />
        : <Film className="size-4" />}
    </span>
  );
}
