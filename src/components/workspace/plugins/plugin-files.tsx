"use client";

import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";

import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { formatSize } from "@/lib/file-size";
import { useLocale } from "@/lib/locale-provider";

type Held = { bytes: number; entries: number };

/** What a plugin keeps in its own folders, in every workspace together, and a way to clear it. */
export function PluginFilesHeld({ pluginId, name }: { pluginId: string; name: string }) {
  const { locale, messages: { pluginDetail, pluginCatalog } } = useLocale();
  const copy = pluginDetail.files;
  const [held, setHeld] = useState<Held | "unmeasured">();
  const [clearing, setClearing] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let active = true;
    invoke<Held>("plugin_files", { pluginId }).then(
      (found) => { if (active) setHeld(found); },
      () => { if (active) setHeld("unmeasured"); },
    );
    return () => { active = false; };
  }, [pluginId]);

  async function clear() {
    setClearing(true);
    try {
      setHeld(await invoke<Held>("clear_plugin_files", { pluginId }));
    } catch {
      setFailed(true);
      // Some of them may be gone.
      setHeld(await invoke<Held>("plugin_files", { pluginId }).catch(() => "unmeasured" as const));
    } finally {
      setClearing(false);
    }
  }

  if (held === undefined) return null;
  const empty = held !== "unmeasured" && held.entries === 0;
  return (
    <span className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1">
      <span>{held === "unmeasured" ? copy.unmeasured
        : empty ? copy.empty : copy.holds.replace("{size}", formatSize(held.bytes, locale))}</span>
      {!empty && <AlertDialog>
        <AlertDialogTrigger asChild>
          <Button variant="outline" size="sm" disabled={clearing}>{copy.clear}</Button>
        </AlertDialogTrigger>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{copy.confirmTitle.replace("{plugin}", name)}</AlertDialogTitle>
            <AlertDialogDescription>{copy.confirmBody}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{pluginCatalog.cancel}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => void clear()}>{copy.clear}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>}
      <AlertDialog open={failed} onOpenChange={setFailed}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{copy.failedTitle.replace("{plugin}", name)}</AlertDialogTitle>
            <AlertDialogDescription>{copy.failed}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter><AlertDialogAction>{pluginDetail.refusedOk}</AlertDialogAction></AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </span>
  );
}
