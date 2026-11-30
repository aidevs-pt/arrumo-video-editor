import { invoke } from "@tauri-apps/api/core";
import { Alert, AlertDescription } from "@/components/ui/alert";
import Link from "next/link";
import { useEffect, useState } from "react";
import { ArrowRightLeft, Check, Shapes } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { useLocale } from "@/lib/locale-provider";
import { workspaceHref } from "../home/workspace-links";

export type MotionStageResult = {
  id: number;
  stage_index: number;
  decision: string | null;
  result: Record<string, unknown>;
};

type MotionPlanStep = { stage: string; review_required: boolean };

export function RunMotionResults({ workspaceId, runId, results, steps, stageIndex }: {
  workspaceId: number;
  runId: number;
  results: MotionStageResult[];
  steps: MotionPlanStep[];
  stageIndex: number;
}) {
  const { messages: { motionLibrary: copy } } = useLocale();
  const items = results.flatMap(({ id, stage_index, decision, result }) => {
    const step = steps[stage_index];
    if (stage_index >= stageIndex || step?.stage !== "assets"
      || !(decision === "approved" || (!step.review_required && decision === null))
      || !Array.isArray(result.motion_items)) return [];
    return result.motion_items.flatMap((item: unknown, index: number) => {
      if (!item || typeof item !== "object" || !("title" in item) || typeof item.title !== "string"
        || !("kind" in item) || (item.kind !== "animation" && item.kind !== "transition")) return [];
      return [{ resultId: id, index, title: item.title, kind: item.kind } as const];
    });
  });

  const [saved, setSaved] = useState<Map<string, number | null>>();
  useEffect(() => {
    let active = true;
    invoke<{ result_id: number; index: number; profile_id: number | null }[]>("saved_run_motion", { workspaceId, runId })
      .then((rows) => { if (active) setSaved(new Map(rows.map((row) => [`${row.result_id}:${row.index}`, row.profile_id]))); })
      .catch(() => { if (active) setSaved(new Map()); });
    return () => { active = false; };
  }, [workspaceId, runId]);

  if (items.length === 0 || !saved) return null;

  return (
    <Card size="sm">
      <CardHeader><CardTitle>{copy.runItems}</CardTitle></CardHeader>
      <CardContent>
        <ul className="divide-y">
          {items.map((item) => {
            const key = `${item.resultId}:${item.index}`;
            return <ResultRow key={key} workspaceId={workspaceId} runId={runId} {...item}
              savedProfile={saved.has(key) ? { profileId: saved.get(key) ?? null } : undefined} />;
          })}
        </ul>
      </CardContent>
    </Card>
  );
}

function ResultRow({ workspaceId, runId, resultId, index, title, kind, savedProfile }: {
  workspaceId: number;
  runId: number;
  resultId: number;
  index: number;
  title: string;
  kind: "animation" | "transition";
  savedProfile?: { profileId: number | null };
}) {
  const { messages: { motionLibrary: copy } } = useLocale();
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState<{ profileId: number | null } | undefined>(savedProfile);
  const [error, setError] = useState(false);

  async function save() {
    if (saving) return;
    setSaving(true);
    setError(false);
    try {
      const item = await invoke<{ settings: { profile_id: number | null } }>("save_motion_result", {
        workspaceId, runId, resultId, index,
      });
      setSaved({ profileId: item.settings.profile_id });
    } catch {
      setError(true);
    } finally {
      setSaving(false);
    }
  }

  const Icon = kind === "transition" ? ArrowRightLeft : Shapes;
  const libraryHref = saved && workspaceHref("motion-library", workspaceId, saved.profileId ?? undefined);
  // One quiet row per item: what it is and whether it is in the library. Saved items link to it there.
  return (
    <li className="flex min-h-11 flex-wrap items-center gap-x-3 gap-y-2 py-1.5 first:pt-0 last:pb-0">
      <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
      <span className="flex min-w-0 flex-1 flex-col">
        {libraryHref
          ? <Link href={libraryHref} title={copy.openSavedItem} className="wrap-anywhere text-sm font-semibold underline-offset-4 hover:underline">{title}</Link>
          : <span className="wrap-anywhere text-sm font-semibold">{title}</span>}
        <span className="text-xs text-muted-foreground">{copy[kind]}</span>
      </span>
      {saved ? <span className="flex items-center gap-1.5 text-sm text-muted-foreground"><Check aria-hidden="true" className="size-4 text-approval" />{copy.inLibrary}</span>
        : <Button type="button" size="sm" variant="outline" disabled={saving}
          aria-label={`${copy.saveRunItem} · ${title}`} onClick={() => void save()}>
          {saving ? copy.saving : copy.saveRunItem}
        </Button>}
      {error && <Alert variant="destructive" role="alert" className="basis-full"><AlertDescription>{copy.runItemError}</AlertDescription></Alert>}
    </li>
  );
}
