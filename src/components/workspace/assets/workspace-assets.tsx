"use client";

import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, type DragDropEvent } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { GenerateAssetDialog } from "./generate-asset-dialog";
import { AudioLines, Copy, Film, Folder, ImageIcon, Layers, PanelRight, SquareCheck, SquareMinus, Trash2, TriangleAlert, Upload } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty";
import { SearchField } from "@/components/ui/search-field";
import { useViewLayout, ViewLayoutControls } from "@/components/workspace/view-layout";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Progress } from "@/components/ui/progress";
import { PageHeader, WorkspaceShell, LoadingShapes } from "@/components/workspace/layout";
import { useLocale } from "@/lib/locale-provider";
import { cn } from "@/lib/utils";
import { ItemContextMenu } from "@/components/workspace/item-context-menu";
import { ConfirmTitleDelete } from "@/components/workspace/confirm-title-delete";
import { AssetDetailsPanel } from "./asset-details-panel";
import { type DescribedAssets, type DescriptionPlan, type DescriptionState, DescriptionNotice } from "./asset-description-notice";
import { type AssetRemoval, describeUses } from "./asset-removal";
import { AssetThumbnail, libraryFit } from "./asset-thumbnail";
import { EMPTY_FILE } from "@/lib/command-answers";

const kinds = ["image", "audio", "video"] as const;
/** The most assets one description request takes, as the backend allows. */
const DESCRIBE_AT_ONCE = 60;
/** What a command answers when the disk is full, as `arrumo_workspaces::DISK_FULL` reads. */
const DISK_FULL = "The disk is full. Free up some space, then try again.";
export type MediaKind = typeof kinds[number];
export type Asset = { id: number; name: string; kind: MediaKind; notes: string };
export type AssetOrganization = { group: string | null; labels: string[] };
type KindFilter = "all" | MediaKind | "missing";
const kindIcons = { all: Layers, image: ImageIcon, audio: AudioLines, video: Film };

export function WorkspaceAssets({ workspace }: { workspace: { id: number; name: string } }) {
  const importing = useRef(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const [assets, setAssets] = useState<Asset[]>();
  const [organizations, setOrganizations] = useState<Record<number, AssetOrganization>>({});
  const [loadError, setLoadError] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [filter, setFilter] = useState<KindFilter>("all");
  const [groupFilter, setGroupFilter] = useState<string | null>(null);
  const [labelFilter, setLabelFilter] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const view = useViewLayout("assets", "grid", [8, 10, 14]);
  const [grouped, setGrouped] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [recent, setRecent] = useState<number[]>([]);
  const [progress, setProgress] = useState<{ completed: number; total: number }>();
  const [importError, setImportError] = useState<"importError" | "importEmpty" | null>(null);
  const [selected, setSelected] = useState<number[]>([]);
  const [description, setDescription] = useState<DescriptionState>();
  /** Bumped when the agent rewrites what the open panel shows, so it reloads. */
  const [revision, setRevision] = useState(0);
  /** How many assets the open removal dialog is for; 0 while it is closed. */
  const [removing, setRemoving] = useState(0);
  const { locale, messages } = useLocale();
  const copy = messages.assetLibrary;
  const bulk = messages.assets.bulkRemoval;
  const workspaceId = workspace.id;

  /** Asks the agent to describe the assets; names those it can't look at before it starts. */
  async function describe(ids: number[]) {
    if (description?.phase === "running") return;
    const named = (id: number) => all.find((asset) => asset.id === id)?.name ?? String(id);
    try {
      const plan = await invoke<DescriptionPlan>("plan_asset_descriptions", { workspaceId, assetIds: ids });
      if (!plan.eligible.length) {
        setDescription({ phase: "none", omitted: plan.omitted });
        return;
      }
      setDescription({ phase: "running", label: plan.eligible.length === 1 ? named(plan.eligible[0]) : plan.eligible.length, omitted: plan.omitted });
      const described: Asset[] = [];
      const omitted = [...plan.omitted];
      // The agent describes up to DESCRIBE_AT_ONCE assets per request; each batch is saved as it ends.
      for (let start = 0; start < plan.eligible.length; start += DESCRIBE_AT_ONCE) {
        const result = await invoke<DescribedAssets>("describe_assets",
          { workspaceId, assetIds: plan.eligible.slice(start, start + DESCRIBE_AT_ONCE) });
        const changes = new Map(result.assets.map((asset) => [asset.id, asset]));
        setAssets((rows) => rows?.map((row) => changes.get(row.id) ?? row));
        setOrganizations((current) => ({ ...current, ...result.organization }));
        setRevision((value) => value + 1);
        described.push(...result.assets);
        omitted.push(...result.omitted.filter((entry) => !omitted.some(({ assetId }) => assetId === entry.assetId)));
      }
      setDescription({ phase: "done", label: described.length === 1 ? described[0].name : described.length, omitted });
    } catch (error) {
      const phase = error === "agent_unavailable" ? "unavailable" : error === DISK_FULL ? "diskFull" : "error";
      setDescription((current) => ({ phase, omitted: current?.omitted ?? [] }));
    }
  }

  /** Removes the selection together; what is still needed stays selected and is named. */
  async function removeSelected(): Promise<true | string> {
    const ids = [...selected];
    const results = await invoke<{ assetId: number; result: AssetRemoval }[]>("remove_assets", { workspaceId, assetIds: ids });
    const gone = new Set(results.filter(({ result }) => result.state !== "in_use").map(({ assetId }) => assetId));
    setAssets((rows) => rows?.filter((row) => !gone.has(row.id)));
    const kept = results.flatMap(({ assetId, result }) => result.state === "in_use"
      ? [`${assets?.find((asset) => asset.id === assetId)?.name ?? assetId} (${describeUses(result.uses, messages.assets.removal, locale)})`]
      : []);
    if (!kept.length) return true;
    setSelected(ids.filter((id) => !gone.has(id)));
    return bulk.partial.replace("{removed}", String(gone.size)).replace("{total}", String(ids.length))
      .replace("{kept}", () => kept.join("; "));
  }

  useEffect(() => { heading.current?.focus(); }, []);
  useEffect(() => {
    let active = true;
    Promise.all([
      invoke<Asset[]>("list_assets", { workspaceId }),
      invoke<Record<number, AssetOrganization>>("list_asset_organization", { workspaceId }),
    ]).then(([rows, metadata]) => {
      if (!active) return;
      setAssets(rows);
      setOrganizations(metadata);
    }, () => { if (active) setLoadError(true); });
    return () => { active = false; };
  }, [workspaceId, attempt]);

  async function importFiles(paths?: string[]) {
    if (!assets || importing.current) return;
    importing.current = true;
    setImportError(null);
    try {
      const files = paths ?? await open({ multiple: true, title: messages.assets.pickTitle });
      if (!files?.length) return;
      const imported: number[] = [];
      setProgress({ completed: 0, total: files.length });
      for (const [index, source] of files.entries()) {
        try {
          const asset = await invoke<Asset>("import_asset", { workspaceId, source });
          setAssets((rows) => [...(rows ?? []), asset]);
          imported.push(asset.id);
          setRecent((current) => [...current, asset.id]);
        } catch (error) {
          setImportError((current) => current ?? (error === EMPTY_FILE ? "importEmpty" : "importError"));
        } finally {
          setProgress({ completed: index + 1, total: files.length });
        }
      }
      if (imported.length) {
        setFilter("all");
        setGroupFilter(null);
        setLabelFilter(null);
        setSearch("");
      }
    } catch {
      setImportError("importError");
    } finally {
      setProgress(undefined);
      importing.current = false;
    }
  }

  const handleDragDrop = useEffectEvent((event: DragDropEvent) => {
    const available = Boolean(assets) && !importing.current
      && !document.querySelector('[role="dialog"], [role="alertdialog"]');
    setDragging(available && (event.type === "enter" || event.type === "over"));
    if (available && event.type === "drop") void importFiles(event.paths);
  });

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    const subscription = getCurrentWindow().onDragDropEvent(({ payload }) => {
      if (active) handleDragDrop(payload);
    });
    return () => {
      active = false;
      void subscription.then((unlisten) => unlisten(), () => {});
    };
  }, []);

  const all = assets ?? [];
  const groups = [...new Set(Object.values(organizations).flatMap(({ group }) => group ? [group] : []))]
    .sort((left, right) => left.localeCompare(right, locale));
  const labelNames = new Map<string, string>();
  for (const { labels } of Object.values(organizations)) {
    for (const label of labels) if (!labelNames.has(label.toLowerCase())) labelNames.set(label.toLowerCase(), label);
  }
  const labels = [...labelNames.values()].sort((left, right) => left.localeCompare(right, locale));
  const missing = all.filter((asset) => !asset.notes.trim()).length;
  const needle = search.trim().toLocaleLowerCase(locale);
  const visible = all.filter((asset) => {
    const organization = organizations[asset.id];
    const text = [asset.name, asset.notes, organization?.group ?? "", ...(organization?.labels ?? [])].join(" ").toLocaleLowerCase(locale);
    return (filter === "all" || (filter === "missing" ? !asset.notes.trim() : asset.kind === filter))
      && (!groupFilter || organization?.group === groupFilter)
      && (!labelFilter || organization?.labels.some((label) => label.toLowerCase() === labelFilter.toLowerCase()))
      && (!needle || text.includes(needle));
  });
  const sections = grouped && groups.length
    ? [...groups, null].map((group) => ({
      group, items: visible.filter((asset) => (organizations[asset.id]?.group ?? null) === group),
    })).filter(({ items }) => items.length)
    : [{ group: null, items: visible }];
  const selectedAssets = all.filter(({ id }) => selected.includes(id));
  const kindCount = (kind: "all" | MediaKind) => kind === "all" ? all.length : all.filter((asset) => asset.kind === kind).length;
  const filtered = filter !== "all" || groupFilter || labelFilter || needle;

  function toggle(id: number, checked: boolean) {
    setSelected((current) => checked ? [...current, id] : current.filter((value) => value !== id));
  }

  return (
    <WorkspaceShell className="max-w-[120rem]">
      <PageHeader title={messages.assets.title} description={copy.intro.replace("{workspace}", workspace.name)} headingRef={heading}>
        {!loadError && <>
          <GenerateAssetDialog workspaceId={workspaceId} disabled={!assets}
            onCreated={(ids) => { setRecent((current) => [...current, ...ids]); setAttempt((value) => value + 1); }} />
          <Button onClick={() => void importFiles()} disabled={!assets || progress !== undefined}>
            <Upload data-icon="inline-start" />{copy.upload}
          </Button>
        </>}
      </PageHeader>
      {loadError ? (
        <Alert variant="destructive">
          <AlertDescription>{messages.assets.loadError}</AlertDescription>
          <Button variant="outline" onClick={() => { setLoadError(false); setAttempt((value) => value + 1); }}>{messages.assets.retry}</Button>
        </Alert>
      ) : !assets ? (
        <LoadingShapes label={messages.assets.loading} shape="tiles" />
      ) : (
        <div className={cn("grid items-start gap-6 lg:grid-cols-[13rem_minmax(0,1fr)]",
          selectedAssets.length > 0 && "xl:grid-cols-[13rem_minmax(0,1fr)_22rem]")}>
          <nav aria-label={copy.kinds} className="flex flex-wrap items-start gap-x-6 gap-y-3 lg:flex-col lg:flex-nowrap lg:items-stretch lg:gap-6">
            <ul className="flex flex-wrap gap-1 lg:flex-col">
              {(["all", ...kinds] as const).map((kind) => {
                const Icon = kindIcons[kind];
                const active = filter === kind && !groupFilter && !labelFilter;
                return (
                  <li key={kind}>
                    <button type="button" aria-pressed={active} onClick={() => { setFilter(kind); setGroupFilter(null); setLabelFilter(null); }}
                      className={cn("flex w-full items-center gap-3 rounded-md px-3 py-2 text-start font-semibold hover:bg-secondary",
                        active && "bg-selected text-selected-foreground hover:bg-selected")}>
                      <Icon className={cn("size-4", active && "text-selected-accent")} aria-hidden="true" />
                      <span className="flex-1">{copy[kind === "all" ? "all" : kind === "image" ? "images" : kind === "audio" ? "audio" : "videos"]}</span>
                      <span className={cn("rounded-sm px-1.5 text-sm tabular-nums", active ? "bg-selected-foreground/15" : "bg-secondary")}>{kindCount(kind)}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
            {groups.length > 0 && <div>
              <h2 className="font-sans mb-1 px-3 text-sm font-semibold text-muted-foreground">{copy.groups}</h2>
              <ul className="flex flex-wrap gap-1 lg:flex-col">
                {groups.map((group) => (
                  <li key={group}>
                    <button type="button" aria-pressed={groupFilter === group} onClick={() => setGroupFilter(groupFilter === group ? null : group)}
                      className={cn("flex w-full items-center gap-3 rounded-md px-3 py-2 text-start font-semibold hover:bg-secondary",
                        groupFilter === group && "bg-selected text-selected-foreground hover:bg-selected")}>
                      <Folder className="size-4 shrink-0" aria-hidden="true" />
                      <span className="min-w-0 flex-1 wrap-anywhere">{group}</span>
                      <span className={cn("rounded-sm px-1.5 text-sm tabular-nums", groupFilter === group ? "bg-black/25" : "bg-secondary")}>{all.filter((asset) => organizations[asset.id]?.group === group).length}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </div>}
            {labels.length > 0 && <div>
              <h2 className="font-sans mb-2 px-3 text-sm font-semibold text-muted-foreground">{copy.labels}</h2>
              <ul className="flex flex-wrap gap-1.5 px-1">
                {labels.map((label) => (
                  <li key={label}>
                    <button type="button" aria-pressed={labelFilter === label} onClick={() => setLabelFilter(labelFilter === label ? null : label)}
                      className={cn("flex min-h-7 items-center rounded-sm bg-secondary px-2 text-sm font-semibold hover:bg-accent",
                        labelFilter === label && "bg-selected text-selected-foreground hover:bg-selected")}>
                      {label}
                    </button>
                  </li>
                ))}
              </ul>
            </div>}
            {missing > 0 && <button type="button" onClick={() => { setFilter("missing"); setGroupFilter(null); setLabelFilter(null); }}
              className="flex flex-col items-start gap-1 rounded-xl border border-caution-border bg-caution-surface p-3 text-start text-sm text-caution hover:border-caution">
              <span className="flex items-center gap-2 font-semibold"><TriangleAlert className="size-4" aria-hidden="true" />
                {missing === 1 ? copy.missingOne : copy.missing.replace("{count}", String(missing))}</span>
              <span className="underline underline-offset-4">{copy.showMissing}</span>
            </button>}
          </nav>
          <section aria-label={messages.assets.list} data-dragging={dragging}
            className="flex min-w-0 flex-col gap-4 rounded-xl outline-offset-4 data-[dragging=true]:outline-2 data-[dragging=true]:outline-primary">
            <div className="flex flex-wrap gap-3">
              <SearchField value={search} onChange={setSearch} label={copy.search} className="min-w-56 flex-1" inputClassName="h-(--control-h)" />
              {groups.length > 0 && <NativeSelect aria-label={copy.groupBy} value={grouped ? "group" : ""}
                onChange={(event) => setGrouped(event.target.value === "group")}>
                <NativeSelectOption value="">{copy.noGrouping}</NativeSelectOption>
                <NativeSelectOption value="group">{copy.groupBy}</NativeSelectOption>
              </NativeSelect>}
              {all.length > 0 && <ViewLayoutControls layout={view.layout} size={view.size} onLayout={view.setLayout} onSize={view.setSize} />}
            </div>
            {selected.length > 0 && <div className="flex flex-wrap items-center gap-2 rounded-xl bg-secondary px-4 py-2.5" role="status">
              <span className="me-auto font-semibold tabular-nums">{selected.length === 1 ? copy.selectedOne : copy.selected.replace("{count}", String(selected.length))}</span>
              <Button variant="outline" size="sm" className="border-border bg-card" onClick={() => setSelected(visible.map(({ id }) => id))}>{copy.selectAll}</Button>
              <Button variant="outline" size="sm" className="border-border bg-card" onClick={() => setSelected([])}>{copy.clear}</Button>
              {selected.length > 1 && <Button variant="outline" size="sm" className="border-border bg-card text-destructive"
                onClick={() => setRemoving(selected.length)}>
                <Trash2 data-icon="inline-start" />{bulk.button}
              </Button>}
              {/* Stays mounted when assets are kept, so the dialog can say which and why. */}
              <ConfirmTitleDelete hideTrigger open={removing > 0} onOpenChange={(open) => { if (!open) setRemoving(0); }}
                title={bulk.phrase} disabled={false}
                copy={{ ...bulk, deleteTitle: bulk.deleteTitle.replace("{count}", String(removing)) }}
                onConfirm={() => removeSelected()} onDelete={() => setSelected([])} />
            </div>}
            {description && <DescriptionNotice state={description} onClose={() => setDescription(undefined)} />}
            {progress && <div role="status" className="flex flex-col gap-2 text-sm">
              {copy.uploading.replace("{done}", String(progress.completed)).replace("{total}", String(progress.total))}
              <Progress aria-hidden="true" value={progress.completed / progress.total * 100} />
            </div>}
            {importError && <Alert variant="destructive"><AlertDescription>{messages.assets[importError]}</AlertDescription></Alert>}
            {all.length === 0 ? (
              <Empty className="min-h-64">
                <EmptyHeader>
                  <EmptyMedia variant="icon"><Upload /></EmptyMedia>
                  <EmptyTitle>{copy.empty}</EmptyTitle>
                  <EmptyDescription>{copy.emptyHint}</EmptyDescription>
                </EmptyHeader>
                <Button onClick={() => void importFiles()}>{copy.upload}</Button>
              </Empty>
            ) : visible.length === 0 ? (
              <div className="flex flex-wrap items-center gap-3 border-y py-6 text-muted-foreground">
                {copy.noMatches}
                {filtered && <Button variant="outline" size="sm" onClick={() => { setFilter("all"); setGroupFilter(null); setLabelFilter(null); setSearch(""); }}>{copy.showAll}</Button>}
              </div>
            ) : sections.map(({ group, items }) => (
              <div key={group ?? "ungrouped"} className="flex flex-col gap-2">
                {sections.length > 1 && <h2 className="font-sans flex items-center gap-2 text-base font-bold">
                  <Folder className="size-4" aria-hidden="true" />{group ?? messages.assets.ungrouped}
                </h2>}
                <ul {...view.listProps} className="group/view stagger grid gap-3 data-[layout=grid]:grid-cols-[repeat(auto-fill,minmax(min(var(--card-min),100%),1fr))] data-[layout=list]:gap-0 data-[layout=list]:divide-y data-[layout=list]:border-y 2xl:data-[layout=grid]:gap-4">
                  {items.map((asset) => {
                    const checked = selected.includes(asset.id);
                    const isNew = recent.includes(asset.id);
                    const organization = organizations[asset.id];
                    const Icon = kindIcons[asset.kind];
                    return (
                      <ItemContextMenu key={asset.id} label={asset.name} items={[
                        { label: messages.assets.edit, icon: PanelRight, onSelect: () => setSelected([asset.id]) },
                        { label: checked ? messages.assets.unselectAsset : messages.assets.selectAsset, icon: checked ? SquareMinus : SquareCheck, onSelect: () => toggle(asset.id, !checked) },
                        { label: messages.assets.copyName, icon: Copy, group: true, onSelect: () => void navigator.clipboard.writeText(asset.name).catch(() => undefined) },
                      ]}>
                      <li className="min-w-0">
                        <div className={cn("group/asset relative flex flex-col gap-1.5 rounded-md border-2 border-transparent p-1 [--nest-radius:var(--radius-md)] [--nest-gap:6px] transition-colors duration-150 hover:border-border group-data-[layout=list]/view:flex-row group-data-[layout=list]/view:flex-wrap group-data-[layout=list]/view:items-center group-data-[layout=list]/view:gap-x-3 group-data-[layout=list]/view:py-1.5",
                          isNew && "border-attention hover:border-attention", checked && "border-primary hover:border-primary")}>
                          <button type="button" className="block text-start group-data-[layout=list]/view:w-20 group-data-[layout=list]/view:shrink-0" onClick={() => setSelected([asset.id])}
                            aria-label={`${messages.assets.edit}, ${asset.name}`}>
                            <AssetThumbnail workspaceId={workspaceId} assetId={asset.id} kind={asset.kind}
                              {...libraryFit(asset)} className="aspect-[4/3] w-full rounded-nested!" />
                          </button>
                          {isNew && <span className="pointer-events-none absolute start-2.5 top-2.5 rounded-sm bg-attention px-1.5 text-xs font-bold text-ink">{copy.new}</span>}
                          <Checkbox className={cn("absolute end-2.5 top-2.5 bg-card transition-opacity duration-(--duration-press) group-data-[layout=list]/view:static group-data-[layout=list]/view:order-last",
                            selected.length === 0 && "pointer-fine:opacity-0 pointer-fine:group-hover/asset:opacity-100 pointer-fine:group-focus-within/asset:opacity-100")} checked={checked}
                            aria-label={`${messages.assets.selectAsset}, ${asset.name}`} onCheckedChange={(value) => toggle(asset.id, value === true)} />
                          <span className="flex min-w-0 items-center gap-1.5 px-1 text-sm group-data-[layout=list]/view:flex-1 group-data-[layout=list]/view:basis-48">
                            <Icon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                            <span className="truncate" title={asset.name}>{asset.name}</span>
                            {!asset.notes.trim() && <TriangleAlert className="ms-auto size-3.5 shrink-0 text-[oklch(55%_.14_70)]" aria-label={copy.noContext} />}
                          </span>
                          {(organization?.labels.length ?? 0) > 0 && <span className="flex flex-wrap gap-1 px-1">
                            {organization?.labels.map((label) => <span key={label}
                              className="max-w-full truncate rounded-sm bg-secondary px-1.5 py-0.5 text-xs font-semibold">{label}</span>)}
                          </span>}
                        </div>
                      </li>
                      </ItemContextMenu>
                    );
                  })}
                </ul>
              </div>
            ))}
            {all.length > 0 && <p className="rounded-xl border border-dashed p-4 text-center text-sm text-muted-foreground">{copy.dropHint}</p>}
          </section>
          {selectedAssets.length > 0 && <AssetDetailsPanel key={`${selected.join("-")}:${revision}`} workspaceId={workspaceId} assets={selectedAssets}
            organizations={organizations} onClose={() => setSelected([])}
            describing={description?.phase === "running"} onDescribe={() => void describe(selected)}
            onSaved={(updated, organization) => {
              const changes = new Map(updated.map((asset) => [asset.id, asset]));
              setAssets((rows) => rows?.map((row) => changes.get(row.id) ?? row));
              setOrganizations((current) => ({ ...current, ...organization }));
            }}
            onCreated={(id) => { setRecent((current) => [...current, id]); setAttempt((value) => value + 1); }}
            onReplaced={(previous, replacement) => {
              setAssets((rows) => rows?.map((row) => row.id === previous ? replacement : row));
              setOrganizations(({ [previous]: organization, ...rest }) => organization ? { ...rest, [replacement.id]: organization } : rest);
              setSelected([replacement.id]);
              setRecent((current) => [...current, replacement.id]);
            }}
            onRemoved={(id) => {
              setAssets((rows) => rows?.filter((row) => row.id !== id));
              setSelected([]);
            }} />}
        </div>
      )}
    </WorkspaceShell>
  );
}
