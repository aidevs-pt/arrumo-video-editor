"use client";

import { invoke } from "@tauri-apps/api/core";
import { useRouter, useSearchParams } from "next/navigation";
import { useEffect, useState } from "react";
import { GeneratingFlow } from "@/components/glass/generating-flow";
import { Button } from "@/components/ui/button";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { useStudioTrail } from "@/components/workspace/home/studio-trail";
import { profileHref } from "@/components/workspace/home/workspace-links";
import { useWorkspaceCatalog, workspaceHref } from "@/components/workspace/home/workspace-router";
import { BackLink, pageTitleClass, WorkspaceShell } from "@/components/workspace/layout";
import { cn } from "@/lib/utils";
import { Skeleton } from "@/components/ui/skeleton";
import { useLocale } from "@/lib/locale-provider";
import { ConfirmTitleDelete } from "../confirm-title-delete";
import { GenerationRunControls, GenerationRunPanels, runNeedsReview, runTitle, type Run, type RunAction } from "./generation-run-row";

export function GenerationRunRoute() {
  const { workspace } = useWorkspaceCatalog();
  const query = useSearchParams();
  const rawRun = query.get("run") ?? "";
  const runId = Number(rawRun);
  if (!workspace) return null;
  return <GenerationRunDetail key={`${workspace.id}-${rawRun}`} workspaceId={workspace.id}
    runId={/^[1-9]\d*$/.test(rawRun) && Number.isSafeInteger(runId) ? runId : null} />;
}

function GenerationRunDetail({ workspaceId, runId }: { workspaceId: number; runId: number | null }) {
  const { messages } = useLocale();
  const copy = messages.queue;
  const router = useRouter();
  const [run, setRun] = useState<Run | null>();
  const [loadError, setLoadError] = useState(false);
  const [controlError, setControlError] = useState(false);
  const [pending, setPending] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (runId === null || pending) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const next = await invoke<Run | null>("get_generation_run", { workspaceId, runId });
        if (!active) return;
        setRun(next);
        setLoadError(false);
      } catch {
        if (active) setLoadError(true);
      }
      if (active) timer = setTimeout(refresh, 2000);
    }
    void refresh();
    return () => { active = false; clearTimeout(timer); };
  }, [attempt, pending, runId, workspaceId]);

  async function control(id: number, action: RunAction) {
    if (pending) return;
    setPending(true);
    setControlError(false);
    try {
      setRun(await invoke<Run>("control_generation", { workspaceId, runId: id, action }));
    } catch {
      setControlError(true);
    } finally {
      setPending(false);
    }
  }

  const profile = run?.snapshot.profile;
  useStudioTrail([
    { label: messages.studio.videos, href: workspaceHref("generations", workspaceId) },
    ...(profile ? [{ label: profile.name, href: profileHref(workspaceId, profile.id) }] : []),
    { label: run ? runTitle(run) : copy.runDetail },
  ]);
  const problem = runId === null || run === null ? copy.missingRun : loadError ? copy.loadError : undefined;
  return (
    <div className="relative isolate min-h-[calc(100svh-3.5rem)] bg-agent text-white md:min-h-[calc(100svh-4.5rem)]">
      <GeneratingFlow working={run?.state === "running" && !runNeedsReview(run)}
        className="absolute inset-x-0 top-0 -z-10 h-[min(100%,44rem)] [mask-image:linear-gradient(to_bottom,#000_55%,transparent)]" />
      <WorkspaceShell className="flex max-w-[120rem] flex-col gap-5">
        <header className="flex min-w-0 flex-col gap-5">
          <div className="flex flex-wrap items-center justify-between gap-3 *:mb-0">
            <BackLink onColor href={workspaceHref("generations", workspaceId)}>{messages.studio.videos}</BackLink>
            {run && (
              <GenerationRunControls run={run} disabled={pending} onControl={control}
                deleteMenu={(open, setOpen) => <ConfirmTitleDelete title={runTitle(run)} disabled={pending} copy={copy} hideTrigger
                  open={open} onOpenChange={setOpen}
                  onConfirm={(confirmedTitle) => invoke<boolean>("delete_generation", {
                    workspaceId, runId: run.id, confirmedTitle,
                  })}
                  onDelete={() => router.replace(workspaceHref("generations", workspaceId))} />} />
            )}
          </div>
          <h1 className={cn(pageTitleClass(), "max-w-[40ch] text-balance wrap-anywhere")}>
            {run ? runTitle(run) : copy.runDetail}
          </h1>
        </header>
        {problem && <Alert variant="destructive"><AlertDescription>{problem}</AlertDescription>
          {loadError && run !== null && <Button type="button" variant="outline" onClick={() => setAttempt((value) => value + 1)}>{messages.workspaces.retry}</Button>}
        </Alert>}
        {controlError && <Alert variant="destructive"><AlertDescription>{copy.controlError}</AlertDescription></Alert>}
        {run ? <GenerationRunPanels run={run} workspaceId={workspaceId} />
          : !problem && <Skeleton className="min-h-40 bg-white/15" aria-label={copy.loading} />}
      </WorkspaceShell>
    </div>
  );
}
