"use client";

import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { useLaunchDialog } from "@/lib/launch-dialogs";
import { useLocale } from "@/lib/locale-provider";

type StableCopy = { workspaces: string[] };

/** The beta is a separate app and starts empty: once, it offers to copy the stable app's work. */
export function StableCopyPrompt() {
  const { messages: { stableCopy: copy } } = useLocale();
  const [offer, setOffer] = useState<StableCopy>();
  const [state, setState] = useState<"idle" | "copying" | "failed">("idle");
  const open = useLaunchDialog("stable-copy", offer !== undefined);

  useEffect(() => {
    let active = true;
    void invoke<StableCopy | null>("stable_copy_offer")
      .then((next) => { if (active && next) setOffer(next); })
      .catch(() => {});
    return () => { active = false; };
  }, []);

  function skip() {
    void invoke("decline_stable_copy").catch(() => {});
    setOffer(undefined);
  }

  async function bring() {
    setState("copying");
    try {
      await invoke("copy_from_stable");
      await invoke("restart_to_restore");
    } catch {
      setState("failed");
    }
  }

  return (
    <AlertDialog open={open}>
      <AlertDialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto">
        <AlertDialogHeader>
          <AlertDialogTitle>{copy.title}</AlertDialogTitle>
          <AlertDialogDescription>{copy.body}</AlertDialogDescription>
        </AlertDialogHeader>
        {offer && (
          <div className="flex min-w-0 flex-col gap-1.5 text-sm">
            <p className="text-muted-foreground">{copy.workspaces}</p>
            <ul className="flex min-w-0 flex-col gap-1 font-semibold">
              {offer.workspaces.map((name, index) => <li key={index} className="truncate">{name}</li>)}
            </ul>
          </div>
        )}
        <p className="text-sm text-muted-foreground">{copy.later}</p>
        {state === "failed" && <Alert variant="destructive"><AlertDescription>{copy.failed}</AlertDescription></Alert>}
        <AlertDialogFooter>
          <Button variant="outline" disabled={state === "copying"} onClick={skip}>{copy.skip}</Button>
          <Button disabled={state === "copying"} onClick={() => void bring()}>{state === "copying" ? copy.copying : copy.copy}</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
