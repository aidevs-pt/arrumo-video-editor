"use client";

import { TabNav } from "@/components/ui/tab-nav";
import { PageHeader } from "@/components/workspace/layout";
import { invoke } from "@tauri-apps/api/core";
import { Upload } from "lucide-react";
import Link from "next/link";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { workspaceHref } from "@/components/workspace/home/workspace-links";
import { useLocale } from "@/lib/locale-provider";

type CatalogSection = "drafts" | "generations" | "videos";
type Counts = Record<CatalogSection, number> & { reviews: number };
type RunState = { draft_id: number; state: string; pending_review_id: number | null };

/** Counts every section from the same data so the tabs agree with each other, whatever page is open. */
function useCatalogCounts(workspaceId: number, refreshKey?: number) {
  const [counts, setCounts] = useState<Counts>();
  useEffect(() => {
    let active = true;
    Promise.all([
      invoke<{ id: number }[]>("list_video_drafts", { workspaceId }),
      invoke<RunState[]>("list_generation_runs", { workspaceId }),
    ]).then(([drafts, runs]) => {
      if (!active) return;
      const submitted = new Set(runs.map((run) => run.draft_id));
      setCounts({
        drafts: drafts.filter((draft) => !submitted.has(draft.id)).length,
        generations: runs.filter((run) => !["completed", "cancelled"].includes(run.state)).length,
        videos: runs.filter((run) => run.state === "completed").length,
        reviews: runs.filter((run) => run.state === "paused" && run.pending_review_id !== null).length,
      });
    }, () => {});
    return () => { active = false; };
  }, [workspaceId, refreshKey]);
  return counts;
}

export function VideoCatalogHeader({ workspaceId, active, count }: {
  workspaceId: number;
  active: CatalogSection;
  count?: number;
}) {
  const { messages } = useLocale();
  const copy = messages.videoCatalog;
  const counts = useCatalogCounts(workspaceId, count);
  const sections = [
    { id: "drafts", label: copy.drafts },
    { id: "generations", label: copy.generating },
    { id: "videos", label: copy.completed },
  ] as const;

  return (
    <header className="mb-8">
      <PageHeader title={copy.title} description={copy.description} className="mb-0">
        <Button asChild>
          <Link href={`${workspaceHref("drafts", workspaceId)}&compose=1`}>
            <Upload data-icon="inline-start" />{copy.generate}
          </Link>
        </Button>
      </PageHeader>
      <TabNav label={copy.title} className="mt-8" items={sections.map(({ id, label }) => ({
        id, href: workspaceHref(id, workspaceId), current: id === active, label: <>
          {label}
          {counts && (id === "generations" && counts.reviews > 0
            ? <span className="rounded-[5px] bg-attention px-1.5 text-xs font-bold text-ink tabular-nums"
              aria-label={`${counts.generations}, ${counts.reviews} ${messages.productionPlan.reviewRequired}`}>{counts.generations}</span>
            : <span className="rounded-[5px] bg-secondary px-1.5 text-xs tabular-nums text-muted-foreground">{counts[id]}</span>)}
        </>,
      }))} />
    </header>
  );
}
