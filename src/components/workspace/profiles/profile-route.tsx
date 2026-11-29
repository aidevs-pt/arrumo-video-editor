"use client";

import { TabNav } from "@/components/ui/tab-nav";
import { ColorPicker } from "@/components/workspace/color-picker";
import { invoke } from "@tauri-apps/api/core";
import { Palette, Pencil, Upload } from "lucide-react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { useEffect, useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { WorkspaceCalendar } from "@/components/workspace/calendar/workspace-calendar";
import { firstLine } from "@/components/workspace/home/studio-dashboard";
import { useStudioTrail } from "@/components/workspace/home/studio-trail";
import { profileHref, workspaceHref } from "@/components/workspace/home/workspace-links";
import { useWorkspaceCatalog } from "@/components/workspace/home/workspace-router";
import { LoadingShapes, PageHeader, WorkspaceShell, pageTitleClass } from "@/components/workspace/layout";
import { WorkspaceMotionLibrary } from "@/components/workspace/motion-library/workspace-motion-library";
import { useLocale } from "@/lib/locale-provider";
import { cn } from "@/lib/utils";
import { ProfileAssets } from "./profile-assets";
import { ProfileBrand } from "./profile-brand";
import { ProfileContext } from "./profile-context";
import { ProfileFormats } from "./profile-formats";
import { ProfileVideos } from "./profile-videos";

export type Profile = { id: number; name: string; guidance: string; color: string | null; description: string };

const tabIds = ["videos", "context", "brand", "assets", "outputs", "animations", "calendar"] as const;
type ProfileTab = (typeof tabIds)[number];

export function ProfileRoute() {
  const { workspace, navigate } = useWorkspaceCatalog();
  const query = useSearchParams();
  const { messages: { profileFormats: copy } } = useLocale();
  const rawId = query.get("profile") ?? "";
  const tab = tabIds.find((id) => id === query.get("tab")) ?? "videos";
  const profileId = Number(rawId);
  const workspaceId = workspace?.id;
  const valid = /^[1-9]\d*$/.test(rawId) && Number.isSafeInteger(profileId);
  const [result, setResult] = useState<{ workspaceId: number; profileId: number; profile?: Profile }>();

  useEffect(() => {
    if (!workspaceId || !valid) return;
    let active = true;
    invoke<Profile[]>("list_profiles", { workspaceId }).then(
      (profiles) => {
        if (active) setResult({ workspaceId, profileId, profile: profiles.find(({ id }) => id === profileId) });
      },
      () => { if (active) setResult({ workspaceId, profileId }); },
    );
    return () => { active = false; };
  }, [profileId, valid, workspaceId]);

  if (!workspace || !workspaceId) return null;

  const resolved = result?.workspaceId === workspaceId && result.profileId === profileId;
  if (valid && resolved && result.profile) {
    const profile = result.profile;
    const update = (updated: Profile) => {
      setResult({ workspaceId, profileId, profile: updated });
      window.dispatchEvent(new Event("arrumo:profiles-changed"));
    };
    const header = <ProfileHeader workspaceId={workspaceId} profile={profile} tab={tab} onUpdate={update} />;
    if (tab === "outputs") {
      return <ProfileFormats key={`${workspaceId}-${profileId}`} workspaceId={workspaceId} profile={profile}
        header={header} onOutputs={() => navigate("outputs")} />;
    }
    const key = `${workspaceId}-${profileId}`;
    return (
      <WorkspaceShell>
        {header}
        {tab === "videos" && <ProfileVideos key={key} workspaceId={workspaceId} profile={profile} />}
        {tab === "context" && <ProfileContext key={key} workspace={workspace} profile={profile} onUpdate={update} />}
        {tab === "brand" && <ProfileBrand key={key} workspaceId={workspaceId} profile={profile} onUpdate={update} />}
        {tab === "assets" && <ProfileAssets key={key} workspaceId={workspaceId} profile={profile} />}
        {tab === "animations" && <WorkspaceMotionLibrary key={key} workspace={workspace} profileId={profileId} />}
        {tab === "calendar" && <WorkspaceCalendar key={key}
          monthHref={(month) => `${profileHref(workspaceId, profileId)}&tab=calendar&month=${month}`} />}
      </WorkspaceShell>
    );
  }

  return (
    <WorkspaceShell>
      {valid && !resolved ? <LoadingShapes label={copy.loading} shape="page" /> : <>
        <PageHeader title={copy.title} />
        <Alert variant="destructive">
          <AlertDescription>{copy.missingProfile}</AlertDescription>
          <Button variant="outline" onClick={() => navigate("profiles")}>{copy.back}</Button>
        </Alert>
      </>}
    </WorkspaceShell>
  );
}

function ProfileHeader({ workspaceId, profile, tab, onUpdate }: {
  workspaceId: number;
  profile: Profile;
  tab: ProfileTab;
  onUpdate: (profile: Profile) => void;
}) {
  const { messages } = useLocale();
  const copy = messages.profileHub;
  const href = profileHref(workspaceId, profile.id);
  const labels: Record<ProfileTab, string> = {
    videos: copy.videos, context: messages.profiles.context, brand: messages.profiles.brand,
    assets: messages.profiles.assets, outputs: messages.profiles.outputs, animations: copy.animations, calendar: copy.calendar,
  };
  useStudioTrail([{ label: profile.name, href }, { label: labels[tab] }]);
  // Videos introduces the profile; the other tabs shrink the header so their content starts sooner.
  const compact = tab !== "videos";

  return (
    <header className={compact ? "mb-6" : "mb-8"}>
      <span aria-hidden="true" className={cn("block h-2 w-20 rounded-[2px]", compact ? "mb-2" : "mb-3")} style={{ backgroundColor: profile.color ?? "var(--border)" }} />
      <h1 className={cn(pageTitleClass(compact ? "compact" : "page"), "wrap-anywhere", compact && "max-sm:text-[1.75rem]")}>{profile.name}</h1>
      {/* The actions share the description's line, so long profile names keep the full width. */}
      <div className="flex flex-wrap items-end justify-between gap-x-6 gap-y-4">
        <div className="min-w-[min(100%,22rem)] flex-1">
          <ProfileDescription workspaceId={workspaceId} profile={profile} onUpdate={onUpdate} compact={compact} />
        </div>
        <div className="flex flex-wrap gap-3">
          <ProfileColor workspaceId={workspaceId} profile={profile} onUpdate={onUpdate} />
          {/* Long profile names make this label wider than a phone. */}
          <Button asChild className="h-auto min-h-10 max-w-full py-2 text-start whitespace-normal">
            <Link href={`${workspaceHref("drafts", workspaceId, profile.id)}&compose=1`}>
              <Upload data-icon="inline-start" />{copy.generate.replace("{profile}", profile.name)}
            </Link>
          </Button>
        </div>
      </div>
      <TabNav label={copy.tabs} className={compact ? "mt-6" : "mt-8"} items={tabIds.map((id) => ({
        id, href: id === "videos" ? href : `${href}&tab=${id}`, label: labels[id], current: id === tab,
      }))} />
    </header>
  );
}

function ProfileDescription({ workspaceId, profile, onUpdate, compact }: {
  workspaceId: number;
  profile: Profile;
  onUpdate: (profile: Profile) => void;
  compact?: boolean;
}) {
  const { messages: { profileHub: copy } } = useLocale();
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(profile.description);
  const [state, setState] = useState<"idle" | "saving" | "error">("idle");
  const shown = profile.description || firstLine(profile.guidance);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setState("saving");
    try {
      onUpdate(await invoke<Profile>("set_profile_description", { workspaceId, profileId: profile.id, description: value }));
      setEditing(false);
      setState("idle");
    } catch {
      setState("error");
    }
  }

  if (editing) return (
    <form onSubmit={save} className="mt-3 flex max-w-2xl flex-wrap items-center gap-2">
      <Input autoFocus aria-label={copy.description} value={value} maxLength={280} disabled={state === "saving"}
        onChange={(event) => setValue(event.target.value)} className="min-w-64 flex-1"
        onKeyDown={(event) => { if (event.key === "Escape") setEditing(false); }} />
      <Button type="submit" disabled={state === "saving"}>{copy.saveDescription}</Button>
      <Button type="button" variant="ghost" onClick={() => setEditing(false)}>{copy.cancel}</Button>
      {state === "error" && <p role="alert" className="w-full text-sm text-destructive">{copy.saveError}</p>}
    </form>
  );

  return (
    <button type="button" onClick={() => { setValue(profile.description || shown); setEditing(true); }}
      className={cn("group flex max-w-2xl items-baseline gap-2 text-start text-muted-foreground hover:text-foreground", compact ? "mt-2" : "mt-3 text-lg")}
      aria-label={shown ? `${copy.editDescription}: ${shown}` : copy.addDescription}>
      <span className={cn(!shown && "underline decoration-dotted underline-offset-4")}>{shown || copy.addDescription}</span>
      <Pencil aria-hidden="true" className="size-3.5 shrink-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" />
    </button>
  );
}

function ProfileColor({ workspaceId, profile, onUpdate }: {
  workspaceId: number;
  profile: Profile;
  onUpdate: (profile: Profile) => void;
}) {
  const { messages: { profileHub: copy } } = useLocale();
  const [failed, setFailed] = useState(false);

  async function choose(color: string | null) {
    setFailed(false);
    try {
      onUpdate(await invoke<Profile>("update_profile", {
        workspaceId, profileId: profile.id, name: profile.name, guidance: profile.guidance, color,
      }));
    } catch {
      setFailed(true);
    }
  }

  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="outline">
          <Palette data-icon="inline-start" />{copy.color}
          <span aria-hidden="true" className="size-3 rounded-[3px] border" style={{ backgroundColor: profile.color ?? "transparent" }} />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-72">
        <p className="font-semibold">{copy.colorTitle}</p>
        <p className="mb-3 text-sm text-muted-foreground">{copy.colorHint}</p>
        <ColorPicker value={profile.color ?? null} onChange={(color) => void choose(color)}
          label={copy.colorTitle} customLabel={copy.customColor} noneLabel={copy.noColor} />
        {failed && <Alert variant="destructive" role="alert" className="mt-2"><AlertDescription>{copy.saveError}</AlertDescription></Alert>}
      </PopoverContent>
    </Popover>
  );
}
