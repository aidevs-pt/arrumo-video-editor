"use client";

import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, type DragDropEvent } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { ArrowLeft, ArrowRight, Clapperboard, Info, Pencil, Trash2, Upload } from "lucide-react";
import { UsageNotice } from "@/components/workspace/usage/provider-usage";
import { useRouter, useSearchParams } from "next/navigation";
import { useEffect, useEffectEvent, useRef, useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty";
import { Field, FieldLabel } from "@/components/ui/field";
import { MarkdownEditor } from "@/components/markdown/editor";
import { GenerationQueue } from "@/components/workspace/generation/generation-queue";
import { PageHeader, WorkspaceShell, LoadingShapes } from "@/components/workspace/layout";
import { useLocale } from "@/lib/locale-provider";
import { useWorkspaceCatalog } from "../home/workspace-router";
import { useStudioTrail } from "../home/studio-trail";
import { workspaceHref } from "../home/workspace-links";
import { ItemContextMenu } from "@/components/workspace/item-context-menu";
import { ConfirmTitleDelete } from "../confirm-title-delete";
import { DraftSourceClips } from "./draft-source-clips";
import { RawFootageBatch } from "./raw-footage-batch";
import { VideoDetails } from "./video-details";
import { VideoThumbnail } from "../video-thumbnail";
import { useViewLayout, ViewLayoutControls, viewListClass } from "../view-layout";
import { VideoCatalogHeader } from "../videos/video-catalog-header";
import { cn } from "@/lib/utils";
import { ProfileSwatch } from "@/components/workspace/profile-swatch";
import { EMPTY_FILE } from "@/lib/command-answers";

type CatalogEntry = { id: number; name: string; color?: string | null };
type Asset = CatalogEntry & { kind: string };
type Draft = { id: number; title: string; intent: string; profile_id: number | null; source_ids: number[] };

export function WorkspaceDrafts({ workspace, initialProfile, startInQueue = false, startComposing = false, startFromScratch = false, openDraft, onBack }: {
  workspace: CatalogEntry;
  openDraft?: number;
  startInQueue?: boolean;
  startComposing?: boolean;
  startFromScratch?: boolean;
  initialProfile: number | null;

  onBack: () => void;
}) {
  const router = useRouter();
  const [queueView, setQueueView] = useState<{ draftId: number | null } | null>(startInQueue ? { draftId: null } : null);
  const heading = useRef<HTMLHeadingElement>(null);
  const [tab, setTab] = useState<"compose" | "saved">(startComposing ? "compose" : "saved");
  const view = useViewLayout("drafts");
  const [mode, setMode] = useState<"recordings" | "scratch">(startFromScratch ? "scratch" : "recordings");
  const [step, setStep] = useState<"source" | "details">("source");
  const [dragging, setDragging] = useState(false);
  const [notice, setNotice] = useState<string>();
  const [drafts, setDrafts] = useState<Draft[]>();
  const [assets, setAssets] = useState<Asset[]>([]);
  const [profiles, setProfiles] = useState<CatalogEntry[]>([]);
  const [editing, setEditing] = useState<number | null>(null);
  const [deletingDraft, setDeletingDraft] = useState<number>();
  const [title, setTitle] = useState("");
  const titleInput = useRef<HTMLInputElement>(null);
  const newDraft = useRef<Omit<Draft, "id"> | null>(null);
  const openedDraft = useRef(false);
  const [profile, setProfile] = useState(initialProfile);
  const [intent, setIntent] = useState("");
  const [sources, setSources] = useState<number[]>([]);
  const [attempt, setAttempt] = useState(0);
  const [loadError, setLoadError] = useState(false);
  const [error, setError] = useState<"saveError" | "importError" | "importEmpty" | null>(null);
  const [pending, setPending] = useState<"saving" | "importing" | null>(null);
  const workspaceId = workspace.id;
  const { locale, messages } = useLocale();
  const copy = messages.drafts;
  const catalog = messages.videoCatalog;
  const canSave = Boolean(title.trim() && (sources.length || intent.trim()));
  const composing = tab === "compose" && !startInQueue;
  const sourceStep = composing && step === "source";
  useStudioTrail(composing ? [{ label: messages.studio.videos, href: workspaceHref("drafts", workspaceId) }, { label: mode === "scratch" ? catalog.fromScratch : messages.studio.newVideo }] : null);

  useEffect(() => { heading.current?.focus(); }, []);
  useEffect(() => {
    let active = true;
    Promise.all([
      invoke<Draft[]>("list_video_drafts", { workspaceId }),
      invoke<Asset[]>("list_footage", { workspaceId }),
      invoke<CatalogEntry[]>("list_profiles", { workspaceId }),
      invoke<{ draft_id: number }[]>("list_generation_runs", { workspaceId }),
    ]).then(([items, media, entries, runs]) => {
      if (!active) return;
      const submitted = new Set(runs.map((run) => run.draft_id));
      setDrafts(items.filter((draft) => !submitted.has(draft.id) || draft.id === openDraft));
      setAssets(media.filter((asset) => asset.kind === "video"));
      setProfiles(entries);
      const requested = items.find((draft) => draft.id === openDraft);
      if (requested && !openedDraft.current) {
        openedDraft.current = true;
        edit(requested);
      }
    }, () => { if (active) setLoadError(true); });
    return () => { active = false; };
  }, [workspaceId, attempt]);

  async function importClips(dropped?: string[]) {
    if (pending) return;
    setPending("importing");
    setError(null);
    try {
      const files = dropped ?? await open({ title: copy.import, multiple: true,
        filters: [{ name: copy.sources, extensions: ["mp4", "mov", "webm", "mkv", "avi"] }] });
      for (const source of files ?? []) {
        if (!/\.(mp4|mov|webm|mkv|avi)$/i.test(source)) {
          setError("importError");
          continue;
        }
        try {
          const asset = await invoke<Asset>("import_asset", { workspaceId, source, footage: true });
          if (asset.kind !== "video") {
            setError("importError");
            continue;
          }
          setAssets((current) => [...current, asset]);
          setSources((current) => [...current, asset.id]);
        } catch (failure) {
          setError(failure === EMPTY_FILE ? "importEmpty" : "importError");
        }
      }
    } catch {
      setError("importError");
    } finally {
      setPending(null);
    }
  }

  const handleDrag = useEffectEvent((event: DragDropEvent) => {
    const ready = Boolean(drafts) && sourceStep && mode === "recordings" && !pending;
    setDragging(ready && (event.type === "enter" || event.type === "over"));
    if (ready && event.type === "drop") void importClips(event.paths);
  });

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    const subscription = getCurrentWindow().onDragDropEvent(({ payload }) => {
      if (active) handleDrag(payload);
    });
    return () => {
      active = false;
      void subscription.then((unlisten) => unlisten(), () => {});
    };
  }, []);

  function edit(draft: Draft) {
    newDraft.current = { title, intent, profile_id: profile, source_ids: sources };
    setEditing(draft.id);
    setMode(draft.source_ids.length ? "recordings" : "scratch");
    setStep("details");
    setTab("compose");
    setNotice(undefined);
    setTitle(draft.title);
    setProfile(draft.profile_id);
    setIntent(draft.intent);
    setSources(draft.source_ids);
    setError(null);
    window.requestAnimationFrame(() => titleInput.current?.focus());
  }

  function reset() {
    setEditing(null);
    const previous = newDraft.current;
    newDraft.current = null;
    setTitle(previous?.title ?? "");
    setProfile(previous ? previous.profile_id : initialProfile);
    setIntent(previous?.intent ?? "");
    setSources(previous?.source_ids ?? []);
    setError(null);
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending || !canSave || sourceStep) return;
    const submitter = (event.nativeEvent as SubmitEvent).submitter;
    const prepareGeneration = submitter instanceof HTMLButtonElement && submitter.value === "generate";
    setPending("saving");
    setError(null);
    try {
      const draft = await invoke<Draft>(editing === null ? "create_video_draft" : "update_video_draft", {
        workspaceId,
        ...(editing !== null && { draftId: editing }),
        settings: { title, intent, profile_id: profile, source_ids: sources },
      });
      setDrafts((current) => {
        const rows = current ?? [];
        return editing === null ? [...rows, draft] : rows.map((row) => row.id === draft.id ? draft : row);
      });
      reset();
      setNotice(copy.saved);
      setTab("saved");
      if (prepareGeneration) setQueueView({ draftId: draft.id });
    } catch {
      setError("saveError");
    } finally {
      setPending(null);
    }
  }

  if (queueView && drafts) {
    return <GenerationQueue
      workspaceId={workspaceId}
      drafts={drafts}
      initialDraftId={queueView.draftId}
      catalogView={startInQueue}
      onBack={startInQueue ? onBack : () => setQueueView(null)}
    />;
  }

  return (
    <WorkspaceShell>
      {composing ? (
        <>
          <div className="mb-5">
            <ol className="grid max-w-4xl grid-cols-3 gap-1.5 text-sm text-muted-foreground" aria-label={messages.videoDetails.step2}>
              <li aria-current={sourceStep ? "step" : undefined}
                className={cn("before:mb-1.5 before:block before:h-1.5 before:rounded-xs before:transition-colors before:duration-300", sourceStep ? "font-semibold text-primary before:bg-primary" : "font-semibold text-foreground before:bg-foreground")}>
                {mode === "recordings" ? messages.videoDetails.step1 : catalog.scratchStep}
              </li>
              <li aria-current={sourceStep ? undefined : "step"}
                className={cn("before:mb-1.5 before:block before:h-1.5 before:rounded-xs before:transition-colors before:duration-300", !sourceStep ? "font-semibold text-primary before:bg-primary" : "before:bg-border")}>{messages.videoDetails.step2}</li>
              <li className="before:mb-1.5 before:block before:h-1.5 before:rounded-xs before:transition-colors before:duration-300 before:bg-border">{messages.videoDetails.step3}</li>
            </ol>
          </div>
          {sourceStep && <PageHeader headingRef={heading}
            title={mode === "recordings" ? catalog.recordingsHeading : catalog.scratchHeading}
            description={mode === "recordings" ? (editing === null ? messages.batch.intro : copy.sourcesHint) : catalog.scratchIntro} />}
        </>
      ) : <VideoCatalogHeader workspaceId={workspaceId} active={startInQueue ? "generations" : "drafts"} count={startInQueue ? undefined : drafts?.length} />}
      {loadError ? (
        <Alert variant="destructive">
          <AlertDescription>{startInQueue ? messages.queue.loadError : copy.loadError}</AlertDescription>
          <Button type="button" variant="outline" onClick={() => {
            setLoadError(false);
            setAttempt((value) => value + 1);
          }}>{copy.retry}</Button>
        </Alert>
      ) : !drafts ? (
        <LoadingShapes label={copy.loading} shape="rows" />
      ) : (
        composing && sourceStep && mode === "recordings" && editing === null ? (
          <RawFootageBatch workspaceId={workspaceId} clips={assets} pool={sources} profiles={profiles}
            initialProfile={initialProfile} dragging={dragging} importing={pending === "importing"}
            onImport={() => void importClips()} onPoolChange={setSources}
            onScratch={() => { setMode("scratch"); setError(null); }}
            onBack={() => { reset(); setTab("saved"); }}
            onCreated={(created) => {
              setDrafts((current) => [...(current ?? []), ...created]);
              setSources([]);
              edit(created[0]);
            }} />
        ) : composing && !sourceStep ? (
          <VideoDetails workspace={workspace} draftId={editing} profiles={profiles}
            draft={{ title, intent, profile_id: profile, source_ids: sources }}
            onChange={(change) => {
              if (change.title !== undefined) setTitle(change.title);
              if (change.intent !== undefined) setIntent(change.intent);
              if (change.profile_id !== undefined) setProfile(change.profile_id);
            }}
            onSaved={(saved) => {
              setDrafts((current) => current?.some((row) => row.id === saved.id)
                ? current.map((row) => row.id === saved.id ? saved : row) : [...(current ?? []), saved]);
              setEditing(saved.id);
            }}
            onGenerated={(next, runId) => {
              if (next) edit(next);
              else router.push(`/generation-run?workspace=${workspaceId}&run=${runId}`);
            }}
            onBack={() => setStep("source")} />
        ) : composing ? (
          <form onSubmit={save} aria-busy={pending !== null} className="grid max-w-5xl gap-5">
            {sourceStep ? (
              mode === "recordings" ? (
                <>
                  {sources.length === 0 && <Button type="button" variant="outline" className="justify-self-start" disabled={pending !== null}
                    onClick={() => { setMode("scratch"); setError(null); }}>
                    {catalog.scratch}
                  </Button>}
                  <DraftSourceClips assets={assets} sources={sources} disabled={pending !== null} dragging={dragging}
                    importing={pending === "importing"} onImport={() => void importClips()} onChange={setSources} />
                </>
              ) : (
                <div className="grid items-start gap-8 lg:grid-cols-[minmax(0,1fr)_19rem]">
                  <div className="flex min-w-0 flex-col gap-6">
                    <Field>
                      <FieldLabel htmlFor="draft-scratch-intent">{catalog.aimLabel}</FieldLabel>
                      <MarkdownEditor id="draft-scratch-intent" label={catalog.aimLabel} value={intent}
                        disabled={pending !== null} onChange={setIntent} />
                      <p className="text-sm text-muted-foreground">{catalog.aimHint}</p>
                    </Field>
                    {profiles.length > 0 && <fieldset className="flex flex-col gap-2.5">
                      <legend className="mb-2.5 font-semibold">{catalog.profile}</legend>
                      <div className="flex flex-wrap gap-2">
                        {[{ id: null, name: catalog.noProfile, color: null } as const, ...profiles].map((entry) => (
                          <label key={entry.id ?? "none"} className={cn("flex cursor-pointer items-center gap-2 rounded-lg border bg-card px-3 py-2 text-sm transition-colors hover:border-line-strong has-focus-visible:outline-2 has-focus-visible:outline-ring",
                            profile === entry.id && "border-primary")}>
                            <input type="radio" name="scratch-profile" className="size-4 accent-primary" checked={profile === entry.id}
                              disabled={pending !== null} onChange={() => setProfile(entry.id)} />
                            {entry.color && <ProfileSwatch color={entry.color} />}
                            {entry.name}
                          </label>
                        ))}
                      </div>
                    </fieldset>}
                    <Button type="button" variant="ghost" className="self-start" disabled={pending !== null}
                      onClick={() => setMode("recordings")}><Upload data-icon="inline-start" />{catalog.useFootage}</Button>
                  </div>
                  <aside className="flex flex-col gap-3 lg:sticky lg:top-20">
                    <div className="flex flex-col gap-2 rounded-xl bg-secondary p-4 text-sm">
                      <p className="flex items-center gap-2 font-semibold"><Info className="size-4" aria-hidden="true" />{catalog.beforeContinue}</p>
                      <p className="text-muted-foreground">{catalog.beforeContinueBody}</p>
                    </div>
                    <UsageNotice workspaceId={workspaceId} />
                    <Button type="button" size="lg" disabled={pending !== null || !intent.trim()} onClick={() => {
                      setStep("details");
                      window.requestAnimationFrame(() => titleInput.current?.focus());
                    }}>{catalog.detailsNext}<ArrowRight data-icon="inline-end" /></Button>
                    <Button type="button" variant="ghost" disabled={pending !== null} onClick={() => { reset(); setTab("saved"); }}>
                      <ArrowLeft data-icon="inline-start" />{catalog.back}
                    </Button>
                  </aside>
                </div>
              )
            ) : null}
            {error && <Alert variant="destructive"><AlertDescription>{copy[error]}</AlertDescription></Alert>}
            {!(sourceStep && mode === "scratch") && <div className="flex flex-wrap items-center justify-between gap-2 border-t pt-4">
              <Button type="button" variant="ghost" disabled={pending !== null} onClick={() => {
                if (sourceStep) { reset(); setTab("saved"); }
                else setStep("source");
              }}>
                <ArrowLeft data-icon="inline-start" />{sourceStep ? catalog.back : mode === "recordings" ? catalog.source : catalog.scratch}
              </Button>
              {sourceStep ? <Button type="button" disabled={pending !== null || (mode === "recordings" ? !sources.length : !intent.trim())}
                onClick={() => {
                  setStep("details");
                  window.requestAnimationFrame(() => titleInput.current?.focus());
                }}>
                {catalog.detailsNext}<ArrowRight data-icon="inline-end" />
              </Button> : null}
            </div>}
          </form>
        ) : (
          <section className="grid gap-3">
            {notice && <Alert><AlertDescription role="status">{notice}</AlertDescription></Alert>}
            {drafts.length === 0 ? (
              <Empty>
                <EmptyHeader>
                  <EmptyMedia variant="icon"><Clapperboard /></EmptyMedia>
                  <EmptyTitle>{copy.empty}</EmptyTitle>
                  <EmptyDescription>{copy.emptyHint}</EmptyDescription>
                </EmptyHeader>

              </Empty>
            ) : (
              <>
              <ViewLayoutControls className="justify-self-end" layout={view.layout} size={view.size} onLayout={view.setLayout} onSize={view.setSize} />
              <ul aria-label={copy.savedDrafts} className={viewListClass} {...view.listProps}>
                {drafts.map((draft) => {
                  const draftProfile = profiles.find((entry) => entry.id === draft.profile_id);
                  const busy = pending !== null || editing !== null;
                  return (
                    <ItemContextMenu key={draft.id} label={draft.title} items={[
                      { label: catalog.continue, icon: Pencil, disabled: busy, onSelect: () => edit(draft) },
                      { label: copy.deleteDraft, icon: Trash2, destructive: true, group: true, disabled: busy, onSelect: () => setDeletingDraft(draft.id) },
                    ]}>
                    <li className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-2 px-1 py-(--row-pad) lg:grid-cols-[auto_minmax(0,1fr)_auto] group-data-[layout=grid]/view:flex group-data-[layout=grid]/view:h-full group-data-[layout=grid]/view:flex-col group-data-[layout=grid]/view:items-stretch group-data-[layout=grid]/view:rounded-xl group-data-[layout=grid]/view:border group-data-[layout=grid]/view:bg-card group-data-[layout=grid]/view:p-2">
                      <VideoThumbnail title={draft.title} color={draftProfile?.color} small className="w-24 opacity-70 sm:w-36 group-data-[layout=grid]/view:w-full" />
                      <div className="min-w-0 group-data-[layout=grid]/view:px-1">
                        <h2 className="font-sans text-base leading-tight font-semibold wrap-anywhere [font-variation-settings:normal]">{draft.title}</h2>
                        <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-sm text-muted-foreground">
                          {draftProfile && <span className="flex items-center gap-1.5 font-semibold text-foreground">
                            <ProfileSwatch color={draftProfile.color} />{draftProfile.name}</span>}
                          <span>{draft.source_ids.length === 0 ? copy.intentOnly : draft.source_ids.length === 1
                            ? catalog.singleClip : catalog.clipCount.replace("{count}", draft.source_ids.length.toLocaleString(locale))}</span>
                        </div>
                      </div>
                      <div className="col-start-2 flex flex-wrap items-center gap-1.5 lg:col-start-3 group-data-[layout=grid]/view:mt-auto group-data-[layout=grid]/view:px-1 group-data-[layout=grid]/view:pb-1">
                        <Button type="button" size="sm" variant="outline" disabled={pending !== null || editing !== null}
                          aria-label={`${catalog.continue} ${draft.title}`} onClick={() => edit(draft)}>{catalog.continue}</Button>
                        <ConfirmTitleDelete title={draft.title} compact
                          open={deletingDraft === draft.id} onOpenChange={(open) => setDeletingDraft(open ? draft.id : undefined)}
                          copy={{ ...copy, deleteTitle: copy.deleteDraft, deleting: copy.deletingDraft }}
                          onConfirm={(confirmedTitle) => invoke<boolean>("delete_video_draft", {
                            workspaceId, draftId: draft.id, confirmedTitle,
                          })}
                          disabled={pending !== null || editing !== null}
                          onDelete={() => {
                            setDrafts((current) => current?.filter((entry) => entry.id !== draft.id));
                            setNotice(copy.draftDeleted);
                            setTab("saved");
                          }} />
                      </div>
                    </li>
                    </ItemContextMenu>
                  );
                })}
              </ul>
              </>
            )}
          </section>
        )
      )}
    </WorkspaceShell>
  );
}


export function WorkspaceDraftsRoute({ queue = false }: { queue?: boolean }) {
  const { workspace, draftProfile, navigate } = useWorkspaceCatalog();
  const query = useSearchParams();
  const requestedCompose = query.get("compose");
  const openDraft = Number(query.get("draft")) || undefined;
  const compose = requestedCompose === "1" || requestedCompose === "scratch" || draftProfile !== null;
  return workspace ? <WorkspaceDrafts key={`${workspace.id}-${queue}-${draftProfile}-${requestedCompose}-${openDraft}`}
    workspace={workspace} initialProfile={draftProfile} startInQueue={queue} startComposing={compose} startFromScratch={requestedCompose === "scratch"}
    openDraft={openDraft}
    onBack={() => navigate("drafts")} /> : null;
}
