"use client";

import { invoke } from "@tauri-apps/api/core";
import { ArrowUpRight, LoaderCircle } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { CopyButton } from "@/components/ui/copy-button";
import { Skeleton } from "@/components/ui/skeleton";
import { StatusNote } from "@/components/ui/status-note";
import { useLocale } from "@/lib/locale-provider";

type Connection = { program: string | null; server: string; appImage: boolean; version: string };
type SkillState = "missing" | "current" | "outdated" | "other";
type ServerState = "missing" | "current" | "other" | "unknown";
type AgentSetup = {
  pluginId: string;
  label: string;
  available: boolean;
  skill: SkillState;
  skillPath: string | null;
  server: ServerState;
  serverDetails: string | null;
};
type Pending = { setup: AgentSetup; action: "set-up" | "remove" };

const docs = (locale: string) =>
  `https://www.aidevs.pt${locale === "en" ? "" : `/${locale}`}/tools/arrumo/docs/developer/connect`;

/** How an agent connects to this installation of Arrumo: set up for it, by hand, or by prompt. */
export function ConnectAgent() {
  const { locale, messages: { settings: text } } = useLocale();
  const [connection, setConnection] = useState<Connection | null>();

  useEffect(() => {
    let active = true;
    invoke<Connection>("agent_connection").then((value) => { if (active) setConnection(value); }, () => { if (active) setConnection(null); });
    return () => { active = false; };
  }, []);

  if (connection === undefined) return <Skeleton className="h-48" />;
  if (connection === null) return null;
  const program = connection.program;
  const config = program && JSON.stringify({ mcpServers: { [connection.server]: { command: program, args: ["mcp"] } } }, null, 2);

  return (
    <section aria-labelledby="settings-connect-agent">
      <h2 id="settings-connect-agent" className="mb-1 section-title">{text.connectHeading}</h2>
      <p className="mb-3 text-sm text-muted-foreground">{text.connectIntro}</p>
      {program && config ? <div className="flex flex-col gap-4">
        <AgentSetups program={program} />
        <div className="divide-y rounded-xl border bg-card">
          <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-4">
            <div className="min-w-0 flex-1 basis-64">
              <p id="settings-connect-program" className="font-semibold">{text.connectProgram}</p>
              <code aria-labelledby="settings-connect-program" className="block truncate font-mono text-sm text-muted-foreground" title={program}>{program}</code>
            </div>
            <CopyButton iconOnly value={program} />
          </div>
          <div className="flex flex-col gap-3 px-5 py-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <p id="settings-connect-config" className="font-semibold">{text.connectConfig}</p>
              <CopyButton variant="outline" value={config} label={text.connectCopyConfig} />
            </div>
            <pre aria-labelledby="settings-connect-config" className="overflow-x-auto rounded-lg bg-muted p-3 font-mono text-sm">{config}</pre>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-4">
            <div className="min-w-0 flex-1 basis-64">
              <p className="font-semibold">{text.promptHeading}</p>
              <p className="text-sm text-muted-foreground">{text.promptHint}</p>
            </div>
            <CopyButton variant="outline" label={text.promptCopy}
              value={text.prompt.replace("{version}", connection.version).replace("{program}", program)} />
          </div>
        </div>
      </div> : <Alert><AlertDescription>{connection.appImage ? text.connectAppImage : text.connectDevelopment}</AlertDescription></Alert>}
      <a href={docs(locale)} target="_blank" rel="noreferrer"
        className="mt-3 inline-flex w-fit items-center gap-1 text-sm font-semibold text-anchor underline underline-offset-4">
        {text.connectDocs}<ArrowUpRight aria-hidden="true" className="size-4" />
      </a>
    </section>
  );
}

/** One row per agent whose plugin says how to install Arrumo's skill and MCP server. */
function AgentSetups({ program }: { program: string }) {
  const { messages: { settings: text } } = useLocale();
  const [setups, setSetups] = useState<AgentSetup[]>();
  const [pending, setPending] = useState<Pending>();
  const [working, setWorking] = useState<string>();
  const [note, setNote] = useState<{ tone: "done" | "error"; text: string }>();

  const load = useCallback(() => invoke<AgentSetup[]>("agent_setups").then(setSetups, () => setSetups([])), []);
  useEffect(() => { void load(); }, [load]);

  if (setups === undefined) return <Skeleton className="h-24" />;
  if (setups.length === 0) return null;

  async function run({ setup, action }: Pending) {
    setPending(undefined);
    setWorking(setup.pluginId);
    setNote(undefined);
    try {
      const updated = action === "set-up"
        ? await invoke<AgentSetup>("set_up_agent", { pluginId: setup.pluginId, replaceOther: true })
        : await invoke<AgentSetup>("remove_agent_setup", { pluginId: setup.pluginId });
      setSetups((current) => current?.map((entry) => entry.pluginId === updated.pluginId ? updated : entry));
      setNote({ tone: "done", text: (action === "set-up" ? text.setupDone : text.removeDone).replace("{agent}", setup.label) });
    } catch (error) {
      setNote({ tone: "error", text: text.setupFailed.replace("{agent}", setup.label).replace("{error}", String(error)) });
      void load();
    } finally {
      setWorking(undefined);
    }
  }

  const ready = (setup: AgentSetup) => setup.skill === "current" && setup.server === "current";
  const ours = (setup: AgentSetup) => ["current", "outdated"].includes(setup.skill) || setup.server === "current";
  const other = (setup: AgentSetup) => setup.skill === "other" || setup.server === "other";
  const status = (setup: AgentSetup) => !setup.available ? text.setupNoCli.replace("{agent}", setup.label)
    : ready(setup) ? text.setupReady
    : other(setup) ? text.setupOther
    : setup.skill === "outdated" ? text.setupOutdated
    : ours(setup) ? text.setupPartly
    : text.setupNone;

  return (
    <div className="rounded-xl border bg-card">
      <div className="border-b px-5 py-4">
        <p className="font-semibold">{text.setupHeading}</p>
        <p className="text-sm text-muted-foreground">{text.setupIntro}</p>
      </div>
      <ul className="divide-y">
        {setups.map((setup) => (
          <li key={setup.pluginId} className="flex flex-wrap items-center justify-between gap-3 px-5 py-4">
            <div className="min-w-0 flex-1 basis-48">
              <p className="font-semibold">{setup.label}</p>
              <p className="text-sm text-muted-foreground">{status(setup)}</p>
            </div>
            {setup.available && <div className="flex gap-2">
              {ours(setup) && <Button variant="outline" disabled={working !== undefined}
                onClick={() => setPending({ setup, action: "remove" })}>{text.setupRemove}</Button>}
              {!ready(setup) && <Button variant={ours(setup) ? "outline" : "default"} disabled={working !== undefined}
                onClick={() => setPending({ setup, action: "set-up" })}>
                {working === setup.pluginId && <LoaderCircle className="animate-spin" data-icon="inline-start" aria-hidden="true" />}
                {setup.skill === "outdated" ? text.setupUpdate : text.setupAction}
              </Button>}
            </div>}
          </li>
        ))}
      </ul>
      {note && <StatusNote tone={note.tone} className="px-5 pb-4">{note.text}</StatusNote>}
      <AlertDialog open={pending !== undefined} onOpenChange={(open) => { if (!open) setPending(undefined); }}>
        <AlertDialogContent>
          {pending && <>
            <AlertDialogHeader>
              <AlertDialogTitle>{(pending.action === "set-up" ? text.setupTitle : text.removeTitle).replace("{agent}", pending.setup.label)}</AlertDialogTitle>
              <AlertDialogDescription>{pending.action === "set-up" ? text.setupWill : text.removeDescription}</AlertDialogDescription>
            </AlertDialogHeader>
            {pending.action === "set-up" && <div className="flex min-w-0 flex-col gap-3 text-sm">
              <ul className="flex list-disc flex-col gap-1 pl-5">
                {pending.setup.skill !== "current" && pending.setup.skillPath &&
                  <li className="break-all">{text.setupSkill.replace("{path}", pending.setup.skillPath)}</li>}
                {pending.setup.server !== "current" &&
                  <li className="break-all">{text.setupServer.replace("{program}", program)}</li>}
              </ul>
              {other(pending.setup) && <Alert variant="destructive">
                <AlertDescription className="flex min-w-0 flex-col gap-2">
                  <span>{text.setupReplace}</span>
                  {pending.setup.skill === "other" && pending.setup.skillPath && <code className="break-all font-mono text-xs">{pending.setup.skillPath}</code>}
                  {pending.setup.serverDetails && <pre className="max-h-32 overflow-auto whitespace-pre-wrap break-all font-mono text-xs">{pending.setup.serverDetails}</pre>}
                </AlertDescription>
              </Alert>}
            </div>}
            <AlertDialogFooter>
              <AlertDialogCancel>{text.setupCancel}</AlertDialogCancel>
              <AlertDialogAction variant={pending.action === "remove" ? "destructive" : "default"} onClick={() => void run(pending)}>
                {pending.action === "set-up" ? text.setupConfirm : text.removeConfirm}
              </AlertDialogAction>
            </AlertDialogFooter>
          </>}
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
