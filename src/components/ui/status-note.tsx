import { CircleCheck } from "lucide-react";
import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** A short live message under a form or action: "Saved", "Exported to Downloads", a hint while
 * something works. `done` confirms with a check mark; `error` reads as a problem. */
export function StatusNote({ tone = "neutral", className, children }: {
  tone?: "neutral" | "done" | "error";
  className?: string;
  children: ReactNode;
}) {
  return (
    <p role="status" className={cn("flex items-center gap-1.5 text-sm",
      tone === "done" ? "font-medium text-foreground" : tone === "error" ? "text-destructive" : "text-muted-foreground", className)}>
      {tone === "done" && <CircleCheck className="size-4 shrink-0 text-approval" aria-hidden="true" />}
      <span className="min-w-0">{children}</span>
    </p>
  );
}
