"use client";

import { invoke } from "@tauri-apps/api/core";
import { CalendarDays, Film, House, Images, Layers, PenLine, Plus, Puzzle, Search, Settings2, Shapes, WandSparkles } from "lucide-react";
import { useRouter } from "next/navigation";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Command, CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from "@/components/ui/command";
import { runTitle, type Run } from "@/components/workspace/generation/generation-run-row";
import { useLocale } from "@/lib/locale-provider";
import { platform } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { completedVideoHref, profileHref, workspaceHref } from "./workspace-links";

type SearchProfile = { id: number; name: string };
type SearchResults = { profiles: SearchProfile[]; runs: Run[] };

export function WorkspaceSearch({ workspaceId }: { workspaceId: number }) {
  const router = useRouter();
  const { messages } = useLocale();
  const copy = messages.dashboard;
  const [open, setOpen] = useState(false);
  const [results, setResults] = useState<SearchResults>();
  const [failed, setFailed] = useState(false);
  // Read after mount: the pre-rendered page cannot know the platform.
  const [shortcut, setShortcut] = useState("Ctrl K");
  useEffect(() => { if (platform() === "mac") setShortcut("⌘K"); }, []);

  useEffect(() => {
    function onShortcut(event: KeyboardEvent) {
      if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== "k") return;
      event.preventDefault();
      setOpen((current) => !current);
    }
    window.addEventListener("keydown", onShortcut);
    return () => window.removeEventListener("keydown", onShortcut);
  }, []);

  useEffect(() => {
    if (!open) return;
    let active = true;
    Promise.all([
      invoke<SearchProfile[]>("list_profiles", { workspaceId }),
      invoke<Run[]>("list_generation_runs", { workspaceId }),
    ]).then(
      ([profiles, runs]) => { if (active) { setResults({ profiles, runs }); setFailed(false); } },
      () => { if (active) setFailed(true); },
    );
    return () => { active = false; };
  }, [open, workspaceId]);

  // Every place and creation flow the sidebar and home page offer, so the palette reaches them by name too.
  const pages = [
    { id: "home", label: messages.studio.home, icon: House, href: `/?workspace=${workspaceId}` },
    { id: "videos", label: messages.studio.videos, icon: Film, href: workspaceHref("drafts", workspaceId) },
    { id: "calendar", label: messages.calendar.title, icon: CalendarDays, href: workspaceHref("calendar", workspaceId) },
    { id: "assets", label: messages.assets.title, icon: Images, href: workspaceHref("assets", workspaceId) },
    { id: "animations", label: messages.profileHub.animations, icon: Shapes, href: workspaceHref("motion-library", workspaceId) },
    { id: "profiles", label: messages.profiles.title, icon: Layers, href: workspaceHref("profiles", workspaceId) },
    { id: "plugins", label: messages.pluginCatalog.title, icon: Puzzle, href: `/settings?workspace=${workspaceId}&scope=app&section=plugins` },
    { id: "settings", label: messages.agentSettings.title, icon: Settings2, href: `/settings?workspace=${workspaceId}` },
  ];
  const creates = [
    { id: "generate", label: messages.videoCatalog.generate, icon: WandSparkles, href: `${workspaceHref("drafts", workspaceId)}&compose=1` },
    { id: "scratch", label: messages.videoCatalog.scratch, icon: PenLine, href: `${workspaceHref("drafts", workspaceId)}&compose=scratch` },
    { id: "profile", label: messages.profiles.newProfile, icon: Plus, href: `${workspaceHref("profiles", workspaceId)}&new=1` },
  ];

  function go(path: string) {
    setOpen(false);
    router.push(path);
  }

  return <>
    <Button type="button" variant="outline" onClick={() => setOpen(true)} aria-label={copy.search} aria-keyshortcuts="Control+k Meta+k"
      className="size-(--control-h) justify-center rounded-full border-border bg-card p-0 font-normal text-muted-foreground hover:border-primary hover:bg-card hover:text-foreground sm:w-48 sm:justify-start sm:px-3 lg:w-60">
      <Search />
      <span className="hidden truncate sm:inline">{copy.search}</span>
      <kbd className="ms-auto hidden rounded-full bg-secondary px-2 font-sans text-xs font-semibold text-muted-foreground lg:inline">{shortcut}</kbd>
    </Button>
    <CommandDialog open={open} onOpenChange={setOpen} title={copy.search} description={copy.searchHint}>
      <Command>
        <CommandInput aria-label={copy.searchHint} placeholder={copy.searchHint} />
        <CommandList>
          <CommandEmpty>{copy.noMatches}</CommandEmpty>
          {[{ heading: copy.searchCreate, items: creates }, { heading: copy.searchPages, items: pages }].map(({ heading, items }) => (
            <CommandGroup key={heading} heading={heading}>
              {items.map(({ id, label, icon: Icon, href }) => (
                <CommandItem key={id} value={`go-${id}`} keywords={[label]} onSelect={() => go(href)}>
                  <Icon />{label}
                </CommandItem>
              ))}
            </CommandGroup>
          ))}
          {/* Pages always match, so the empty state never shows; profiles and videos say why they are missing. */}
          {!results && <p role="status" className={cn("px-3 py-2 text-sm", failed ? "text-destructive" : "text-muted-foreground")}>
            {failed ? messages.queue.loadError : messages.queue.loading}
          </p>}
          <CommandGroup heading={messages.profiles.title}>
            {results?.profiles.map((profile) => (
              <CommandItem key={profile.id} value={`profile-${profile.id}`} keywords={[profile.name]} onSelect={() => go(profileHref(workspaceId, profile.id))}>
                <Layers />{profile.name}
              </CommandItem>
            ))}
          </CommandGroup>
          <CommandGroup heading={messages.studio.videos}>
            {results?.runs.map((run) => (
              <CommandItem key={run.id} value={`run-${run.id}`} keywords={[runTitle(run)]}
                onSelect={() => go(run.state === "completed" ? completedVideoHref(workspaceId, run.id) : `/generation-run?workspace=${workspaceId}&run=${run.id}`)}>
                <Film />{runTitle(run)}
              </CommandItem>
            ))}
          </CommandGroup>
        </CommandList>
      </Command>
    </CommandDialog>
  </>;
}
