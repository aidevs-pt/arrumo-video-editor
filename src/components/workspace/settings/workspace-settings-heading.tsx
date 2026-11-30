"use client";

import { TabNav } from "@/components/ui/tab-nav";
import { pageTitleClass } from "@/components/workspace/layout";
import type { Ref } from "react";
import { workspaceHref, type Workspace, type WorkspaceView } from "@/components/workspace/home/workspace-links";
import { useLocale } from "@/lib/locale-provider";

export function WorkspaceSettingsHeading({ workspace, current, headingRef }: {
  workspace: Workspace;
  current: WorkspaceView;
  headingRef?: Ref<HTMLHeadingElement>;
}) {
  const { messages } = useLocale();
  const tabs = [
    ["context", messages.context.title],
    ["brand", messages.brand.title],
    ["assets", messages.assets.title],
    ["outputs", messages.outputs.title],
    ["motion-library", messages.profileHub.animations],
    ["appearance", messages.workspaces.appearance],
  ] as const;
  return <header className="mb-8">
    <h1 tabIndex={-1} ref={headingRef} className={pageTitleClass()}>{messages.studio.workspaceSettings}</h1>
    <p className="mt-2 max-w-[65ch] text-lg text-muted-foreground">{messages.studio.workspaceSettingsHint.replace("{workspace}", workspace.name)}</p>
    <TabNav label={messages.studio.workspaceSettings} className="mt-8" items={tabs.map(([view, label]) => ({
      id: view, href: workspaceHref(view, workspace.id), label, current: view === current,
    }))} />
  </header>;
}
