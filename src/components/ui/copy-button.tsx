"use client";

import { Check, Copy } from "lucide-react";
import { type ComponentProps, useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { InputGroupButton } from "@/components/ui/input-group";
import { useLocale } from "@/lib/locale-provider";

const CONFIRM_MS = 1500;

/** Copies text to the clipboard; `copied` stays true briefly after a successful copy. */
export function useCopy() {
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = useCallback((text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), CONFIRM_MS);
    }, () => {});
  }, []);
  return { copied, copy };
}

type CopyButtonProps = Omit<ComponentProps<typeof Button>, "value" | "onClick" | "children"> & {
  value: string;
  /** What the button says before copying; defaults to "Copy". */
  label?: string;
  /** Icon only, named by its tooltip and accessible label. */
  iconOnly?: boolean;
  /** Renders as an input-group addon button. */
  inGroup?: boolean;
};

/** A button that copies `value` and confirms with a check mark and "Copied". */
export function CopyButton({ value, label, iconOnly = false, inGroup = false, variant = "ghost", size, ...props }: CopyButtonProps) {
  const { messages: { common } } = useLocale();
  const { copied, copy } = useCopy();
  const name = copied ? common.copied : label ?? common.copy;
  const icon = copied ? <Check data-icon={iconOnly ? undefined : "inline-start"} /> : <Copy data-icon={iconOnly ? undefined : "inline-start"} />;
  if (inGroup) {
    return (
      <InputGroupButton type="button" size="icon-sm" aria-label={name} title={name} onClick={() => copy(value)}
        className={props.className}>{icon}</InputGroupButton>
    );
  }
  return (
    <Button type="button" variant={variant} size={size ?? (iconOnly ? "icon-sm" : "sm")} {...props}
      aria-label={iconOnly ? name : undefined} title={iconOnly ? name : undefined} onClick={() => copy(value)}>
      {icon}{!iconOnly && name}
    </Button>
  );
}
