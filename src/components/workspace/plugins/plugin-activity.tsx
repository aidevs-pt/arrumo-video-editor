"use client";

import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";

import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import { useLocale } from "@/lib/locale-provider";

type Activity = {
  id: number;
  workspaceId: number | null;
  subject: string | null;
  outcome: string;
  durationMs: number;
  at: number;
};

/** What a plugin's code did on this computer, newest first. Arrumo keeps no content of a call. */
export function PluginActivity({ pluginId, actionLabel }: {
  pluginId: string;
  actionLabel: (actionId: string) => string;
}) {
  const { locale, messages: { pluginDetail: { activity: copy } } } = useLocale();
  const [entries, setEntries] = useState<Activity[] | null>();
  const [workspaces, setWorkspaces] = useState<Map<number, string>>(new Map());

  useEffect(() => {
    let active = true;
    invoke<Activity[]>("list_plugin_activity", { pluginId }).then(
      (list) => { if (active) setEntries(list); },
      () => { if (active) setEntries(null); },
    );
    // Without the names the entries still say enough, so a failure here is not shown.
    invoke<{ id: number; name: string }[]>("list_workspaces").then(
      (list) => { if (active) setWorkspaces(new Map(list.map(({ id, name }) => [id, name]))); },
      () => {},
    );
    return () => { active = false; };
  }, [pluginId]);

  if (entries === undefined) return <Skeleton className="h-24 w-full" />;
  if (entries === null) return <Alert variant="destructive"><AlertDescription>{copy.loadError}</AlertDescription></Alert>;

  const when = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" });
  const seconds = new Intl.NumberFormat(locale, { style: "unit", unit: "second", unitDisplay: "narrow", maximumFractionDigits: 1 });
  const outcomes = copy.outcomes as Record<string, string>;
  return (
    <div className="flex flex-col gap-3">
      <p className="max-w-2xl text-sm text-muted-foreground">{copy.hint}</p>
      {entries.length === 0 ? <p className="text-muted-foreground">{copy.empty}</p> : (
        <ul className="divide-y rounded-xl border bg-card">
          {entries.map((entry) => {
            const stopped = entry.outcome !== "answered";
            const place = entry.workspaceId === null ? copy.wholeApp : workspaces.get(entry.workspaceId) ?? copy.workspaceGone;
            return (
              <li key={entry.id} className="flex flex-col gap-1 p-4">
                <span className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold">{entry.subject ? actionLabel(entry.subject) : copy.unnamed}</span>
                  <Badge variant={stopped ? "destructive" : "secondary"}>{outcomes[entry.outcome] ?? outcomes.failed}</Badge>
                </span>
                <span className="text-sm text-muted-foreground">
                  <time dateTime={new Date(entry.at * 1000).toISOString()}>{when.format(entry.at * 1000)}</time>
                  {" · "}{place}{" · "}{seconds.format(entry.durationMs / 1000)}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
