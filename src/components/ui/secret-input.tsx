import { CircleCheck } from "lucide-react";
import type { ComponentProps, ReactNode } from "react";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";

const MASK = "••••••••••••••";

/** A field for an API key or other secret. The stored value is never shown: when one exists the
 * placeholder is a mask, and typing replaces it. */
export function SecretInput({ stored, placeholder, className, ...props }: Omit<ComponentProps<typeof Input>, "type"> & {
  stored: boolean;
}) {
  return (
    <Input type="password" autoComplete="new-password" spellCheck={false} maxLength={2048} {...props}
      placeholder={stored ? MASK : placeholder}
      className={cn(stored && "placeholder:tracking-widest placeholder:text-foreground/60", className)} />
  );
}

/** The line under a secret field: whether a value is stored, and where from. */
export function SecretStatus({ stored, id, children, className }: { stored: boolean; id?: string; children: ReactNode; className?: string }) {
  return (
    <p id={id} className={cn("flex items-center gap-1.5 text-sm", stored ? "font-medium text-foreground" : "text-muted-foreground", className)}>
      {stored && <CircleCheck className="size-4 shrink-0 text-approval" aria-hidden="true" />}
      {children}
    </p>
  );
}
