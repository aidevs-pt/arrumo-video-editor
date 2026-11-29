"use client";

import { AnimatePresence, motion, useReducedMotionConfig } from "motion/react";
import { useState } from "react";
import { PluginIcon } from "@/lib/plugin-text";
import { cn } from "@/lib/utils";

export type AgentMood = "working" | "review" | "queued" | "paused" | "failed" | "cancelled" | "done";

// Yellow is kept for what needs the person: waiting for a decision. Working is busy but calm.
const dot: Record<AgentMood, string> = {
  working: "bg-white",
  review: "bg-attention",
  queued: "bg-white/70",
  paused: "bg-white",
  failed: "bg-[oklch(72%_.17_25)]",
  cancelled: "bg-white/50",
  done: "bg-[oklch(78%_.15_150)]",
};
const chip: Record<AgentMood, string> = {
  working: "bg-white/15 text-white ring-1 ring-white/30 ring-inset",
  review: "bg-attention text-ink",
  queued: "bg-white/15 text-white",
  paused: "bg-white text-ink",
  failed: "bg-[oklch(72%_.17_25)] text-ink",
  cancelled: "bg-white/15 text-white",
  done: "bg-[oklch(78%_.15_150)] text-ink",
};

/** Long notes from the agent are folded to a few lines so the review below stays in view. */
const FOLD_AT = 280;

/** What the agent is saying, as a message beside its mark: who it is and what state it is in,
 * then its words. A new message fades in over the old one. */
export function AgentMessage({ agentId, agent, mood, state, text, moreLabel, lessLabel }: {
  agentId?: string | null;
  agent?: string;
  mood: AgentMood;
  state: string;
  text: string;
  moreLabel: string;
  lessLabel: string;
}) {
  const reduceMotion = useReducedMotionConfig() ?? false;
  const [open, setOpen] = useState(false);
  const long = text.length > FOLD_AT;
  const short = text.length <= 120;
  return (
    <div className="flex min-w-0 items-start gap-3 text-white">
      <span className="relative mt-1 shrink-0">
        <PluginIcon pluginId={agentId} tone="dark" className="size-11" />
        <span aria-hidden="true" className="absolute -end-1 -bottom-1 flex size-4 items-center justify-center rounded-full bg-agent">
          {mood === "working" && !reduceMotion && <span className={cn("absolute size-2.5 animate-ping rounded-full opacity-60", dot[mood])} />}
          <span className={cn("relative size-2.5 rounded-full transition-colors duration-300", dot[mood])} />
        </span>
      </span>
      <motion.div role="status" layout={!reduceMotion} transition={{ layout: { duration: 0.32, ease: [0.22, 1, 0.36, 1] } }}
        style={{ borderRadius: "4px 12px 12px 12px" }}
        className="relative min-w-0 max-w-[72ch] border border-white/20 bg-white/[.08] px-4 pt-2.5 pb-3 shadow-[0_8px_24px_-12px_rgb(0_0_0_/_45%)] backdrop-blur-md">
        <motion.p layout={reduceMotion ? false : "position"} className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm font-bold">
          {agent && <span className="text-white/90">{agent}</span>}
          <span className={cn("inline-flex items-center gap-1.5 rounded-sm px-1.5 py-px text-xs font-bold transition-colors duration-300", chip[mood])}>
            {state}
            {mood === "working" && !reduceMotion && <span aria-hidden="true" className="flex gap-0.5">
              {[0, 1, 2].map((index) => <span key={index} className="typing-dot size-1 rounded-full bg-current" style={{ animationDelay: `${index * 160}ms` }} />)}
            </span>}
          </span>
        </motion.p>
        <AnimatePresence mode="popLayout" initial={false}>
          <motion.p key={text} layout={reduceMotion ? false : "position"}
            initial={reduceMotion ? false : { opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }}
            exit={reduceMotion ? undefined : { opacity: 0, y: -4 }} transition={{ duration: 0.22, ease: [0.22, 1, 0.36, 1] }}
            className={cn("mt-1.5 text-pretty wrap-anywhere",
              short ? "text-[clamp(1.0625rem,1.6vw,1.3125rem)] leading-snug font-semibold" : "text-base leading-relaxed",
              long && !open && "line-clamp-4")}>
            {text}
          </motion.p>
        </AnimatePresence>
        {long && <motion.button layout={reduceMotion ? false : "position"} type="button" onClick={() => setOpen((value) => !value)} aria-expanded={open}
          className="mt-1 rounded-xs text-sm font-bold text-white underline underline-offset-4 outline-none hover:text-attention focus-visible:ring-2 focus-visible:ring-white/80">
          {open ? lessLabel : moreLabel}
        </motion.button>}
      </motion.div>
    </div>
  );
}
