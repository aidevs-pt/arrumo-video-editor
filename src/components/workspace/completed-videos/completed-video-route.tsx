"use client";

import { ArrowLeft } from "lucide-react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { useWorkspaceCatalog, workspaceHref } from "@/components/workspace/home/workspace-router";
import { PageHeader, WorkspaceShell } from "@/components/workspace/layout";
import { useLocale } from "@/lib/locale-provider";
import { completedFile } from "../home/workspace-links";
import { CompletedVideoDetail } from "./completed-video-detail";

export function CompletedVideoRoute() {
  const { workspace } = useWorkspaceCatalog();
  const query = useSearchParams();
  const { messages } = useLocale();
  const rawRun = query.get("run") ?? "";
  const runId = Number(rawRun);
  const formatId = Number(query.get("format"));
  const file = completedFile(query.get("file"));
  if (!workspace) return null;

  return (
    <WorkspaceShell>
      {/* A file page leads back to its video instead, from the detail. */}
      {!file && <Button asChild variant="ghost" className="mb-4">
        <Link href={workspaceHref("videos", workspace.id)}>
          <ArrowLeft data-icon="inline-start" />{messages.studio.videos}
        </Link>
      </Button>}
      {/^[1-9]\d*$/.test(rawRun) && Number.isSafeInteger(runId) ? (
        <CompletedVideoDetail key={`${workspace.id}-${runId}-${formatId}`} workspaceId={workspace.id} runId={runId} initialFormatId={formatId} file={file} />
      ) : (
        <>
          <PageHeader title={messages.completedVideo.details} />
          <Alert variant="destructive"><AlertDescription>{messages.completedVideo.loadError}</AlertDescription></Alert>
        </>
      )}
    </WorkspaceShell>
  );
}
