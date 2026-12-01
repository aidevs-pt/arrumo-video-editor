"use client";

import { invoke } from "@tauri-apps/api/core";
import { ArrowUpRight } from "lucide-react";
import { useEffect, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { CopyButton } from "@/components/ui/copy-button";
import { Skeleton } from "@/components/ui/skeleton";
import { useLocale } from "@/lib/locale-provider";

type Connection = { program: string | null; appImage: boolean };

const docs = (locale: string) =>
  `https://www.aidevs.pt${locale === "en" ? "" : `/${locale}`}/tools/arrumo/docs/developer/connect`;

/** The MCP server entry an agent needs to drive this installation of Arrumo. */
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
  const config = connection.program && JSON.stringify({ mcpServers: { arrumo: { command: connection.program, args: ["mcp"] } } }, null, 2);

  return (
    <section aria-labelledby="settings-connect-agent">
      <h2 id="settings-connect-agent" className="mb-1 section-title">{text.connectHeading}</h2>
      <p className="mb-3 text-sm text-muted-foreground">{text.connectIntro}</p>
      {connection.program && config ? <div className="divide-y rounded-xl border bg-card">
        <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-4">
          <div className="min-w-0 flex-1 basis-64">
            <p id="settings-connect-program" className="font-semibold">{text.connectProgram}</p>
            <code aria-labelledby="settings-connect-program" className="block truncate font-mono text-sm text-muted-foreground" title={connection.program}>{connection.program}</code>
          </div>
          <CopyButton iconOnly value={connection.program} />
        </div>
        <div className="flex flex-col gap-3 px-5 py-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <p id="settings-connect-config" className="font-semibold">{text.connectConfig}</p>
            <CopyButton variant="outline" value={config} label={text.connectCopyConfig} />
          </div>
          <pre aria-labelledby="settings-connect-config" className="overflow-x-auto rounded-lg bg-muted p-3 font-mono text-sm">{config}</pre>
        </div>
      </div> : <Alert><AlertDescription>{connection.appImage ? text.connectAppImage : text.connectDevelopment}</AlertDescription></Alert>}
      <a href={docs(locale)} target="_blank" rel="noreferrer"
        className="mt-3 inline-flex w-fit items-center gap-1 text-sm font-semibold text-anchor underline underline-offset-4">
        {text.connectDocs}<ArrowUpRight aria-hidden="true" className="size-4" />
      </a>
    </section>
  );
}
