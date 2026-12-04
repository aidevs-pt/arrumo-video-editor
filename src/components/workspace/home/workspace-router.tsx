"use client";

import { markAppReady } from "@/components/launch-screen";

import { invoke, isTauri } from "@tauri-apps/api/core";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { LoadingShapes, WorkspaceShell } from "@/components/workspace/layout";
import { useLocale } from "@/lib/locale-provider";
import { useDesktopDeepLinks } from "./use-desktop-deep-links";
import { useSystemNotifications } from "./use-system-notifications";
import { WorkspaceFrame } from "./workspace-frame";
import { workspaceHref, type Workspace, type WorkspaceView } from "./workspace-links";
export { workspaceHref, completedVideoHref } from "./workspace-links";

type Status = "loading" | "ready" | "error" | "browser";
const views: WorkspaceView[] = ["profiles", "context", "brand", "assets", "motion-library", "outputs", "appearance", "drafts", "generations", "videos", "calendar"];

/** How often the workspace list is read again while the window is visible. */
const REFRESH_MS = 4000;
/** The workspace opened last, which the app opens again at launch. */
const LAST_WORKSPACE = "arrumo.lastWorkspace";

function lastWorkspace(workspaces: Workspace[]) {
  let saved: string | null = null;
  try { saved = localStorage.getItem(LAST_WORKSPACE); } catch {}
  return workspaces.find((entry) => String(entry.id) === saved) ?? workspaces[0];
}

type WorkspaceCatalog = {
  workspaces: Workspace[];
  status: Status;
  load: () => Promise<void>;
  add: (workspace: Workspace) => void;
  update: (workspace: Workspace) => void;
  workspace: Workspace | undefined;
  navigate: (view: WorkspaceView, profile?: number) => void;
  draftProfile: number | null;
};
const Catalog = createContext<WorkspaceCatalog | null>(null);

export function useWorkspaceCatalog() {
  const catalog = useContext(Catalog);
  if (!catalog) throw new Error("Workspace layout is missing");
  return catalog;
}

export function WorkspaceRouter({ children }: { children: ReactNode }) {
  const router = useRouter();
  useDesktopDeepLinks(router);
  const pathname = usePathname();
  const query = useSearchParams();
  const { messages: { workspaces: copy } } = useLocale();
  const [workspaces, setWorkspaces] = useState<Workspace[]>([]);
  const [status, setStatus] = useState<Status>("loading");
  useSystemNotifications(status === "ready", router.push);
  const section = pathname.replace(/\/$/, "");
  const view = section === "/completed-video" ? "videos"
    : section === "/generation-run" ? "generations"
    : section === "/profile" ? "profiles"
    : views.find((view) => section === `/${view}`);
  const workspaceId = query.get("workspace");
  const workspace = workspaceId
    ? workspaces.find((entry) => String(entry.id) === workspaceId)
    : !section && query.get("manage") !== "1" ? lastWorkspace(workspaces) : undefined;
  const profile = Number(query.get("profile"));
  const draftProfile = Number.isSafeInteger(profile) && profile > 0 ? profile : null;

  const load = useCallback(async () => {
    if (!isTauri()) {
      setStatus("browser");
      return;
    }
    setStatus("loading");
    try {
      setWorkspaces(await invoke<Workspace[]>("list_workspaces"));
      setStatus("ready");
    } catch {
      setStatus("error");
    }
  }, []);

  useEffect(() => { void load(); }, [load]);
  useEffect(() => {
    if (workspace) try { localStorage.setItem(LAST_WORKSPACE, String(workspace.id)); } catch {}
  }, [workspace]);

  // Agents create and rename workspaces over MCP while the app is open.
  useEffect(() => {
    if (status !== "ready") return;
    let latest = "";
    const refresh = () => {
      if (document.visibilityState !== "visible") return;
      invoke<Workspace[]>("list_workspaces").then((list) => {
        const text = JSON.stringify(list);
        if (text === latest) return;
        latest = text;
        setWorkspaces((current) => JSON.stringify(current) === text ? current : list);
      }, () => {});
    };
    const timer = window.setInterval(refresh, REFRESH_MS);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [status]);
  useEffect(() => { if (status !== "loading") markAppReady(); }, [status]);

  function navigate(target: WorkspaceView, profileId?: number) {
    if (workspace) router.push(workspaceHref(target, workspace.id, profileId));
  }

  return (
    <Catalog.Provider value={{
      workspaces, status, load, workspace, navigate, draftProfile,
      add: (entry) => setWorkspaces((current) => [...current, entry]),
      update: (entry) => setWorkspaces((current) => current.map((item) => item.id === entry.id ? entry : item)),
    }}>
      {!section && !workspaces.length ? children : <WorkspaceFrame workspaces={workspaces} workspace={workspace ?? null} view={view ?? "profiles"}
        onSelect={(entry) => router.push(entry ? `/?workspace=${entry.id}` : "/?manage=1")}
        onUpdate={(entry) => setWorkspaces((current) => current.map((item) => item.id === entry.id ? entry : item))}>
        {!view || workspace ? children : (
          <WorkspaceShell>
            {status === "loading" ? <LoadingShapes label={copy.loading} shape="page" /> : (
              <Alert>
                <AlertDescription>{status === "browser" ? copy.desktop : status === "error" ? copy.loadError : copy.missing}</AlertDescription>
                {status === "error" ? <Button variant="outline" onClick={load}>{copy.retry}</Button>
                  : <Button variant="outline" onClick={() => router.push("/")}>{copy.title}</Button>}
              </Alert>
            )}
          </WorkspaceShell>
        )}
      </WorkspaceFrame>}
    </Catalog.Provider>
  );
}
