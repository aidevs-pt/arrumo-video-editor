"use client";

import { Check, TriangleAlert } from "lucide-react";
import { animate, AnimatePresence, motion, useMotionValue, useReducedMotionConfig, useTransform, type ValueAnimationTransition } from "motion/react";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { cn } from "@/lib/utils";
import {
  advanceClock, fillDuration, fillFor, seedClock, segmentPhase, type RunState, type SegmentPhase, type StageClock,
} from "./stage-track-machine";

/** Soft start and long settle: a sweep eases in instead of snapping forward. */
const ease = [0.4, 0, 0.2, 1] as const;

type Step = { stage: string; review_required: boolean };

/** The run's stages as a timeline. The current stage fills while the agent works, sweeps full when
 * its output is ready, and holds still when the run pauses, fails or is cancelled; a playhead on
 * the ruler marks how far it got. Every picture comes from `segmentPhase`, and only the move
 * between two phases is animated, so missed or repeated updates can't leave it in a wrong state. */
export function StageTrack({ runId, steps, stageIndex, runState, awaitingReview, startedAt, label, completeLabel, reviewLabel, goBack }: {
  runId: number;
  /** When the agent started the current stage, in seconds, if known. */
  startedAt?: number;
  steps: Step[];
  stageIndex: number;
  runState: RunState;
  awaitingReview: boolean;
  label: (stage: string) => string;
  completeLabel: string;
  reviewLabel: string;
  /** Returns the go-back control's label when this stage can be reopened. */
  goBack: (index: number) => { label: string; onSelect: () => void } | undefined;
}) {
  const reduceMotion = useReducedMotionConfig() ?? false;
  const previousRun = useRef(runState);
  const [sweep, setSweep] = useState(0);
  useEffect(() => {
    if (runState === "completed" && previousRun.current !== "completed" && !reduceMotion) setSweep((value) => value + 1);
    previousRun.current = runState;
  }, [runState, reduceMotion]);

  return (
    <ol className="relative grid grid-cols-2 gap-x-1 gap-y-3 sm:grid-cols-3 @min-[56rem]/plan:grid-cols-[repeat(var(--stage-count),minmax(0,1fr))]"
      style={{ "--stage-count": steps.length } as CSSProperties}>
      {steps.map((step, index) => (
        <Segment key={step.stage} runId={runId} index={index} stage={step.stage} label={label(step.stage)}
          phase={segmentPhase(index, stageIndex, runState, awaitingReview)} reduceMotion={reduceMotion}
          startedAt={index === stageIndex ? startedAt : undefined}
          srText={[index < stageIndex || runState === "completed" ? completeLabel : "", step.review_required && index === stageIndex ? reviewLabel : ""]}
          goBack={goBack(index)} />
      ))}
      {sweep > 0 && <span key={sweep} aria-hidden="true" className="track-sweep pointer-events-none absolute inset-x-0 top-1.5 h-[30px] overflow-hidden rounded-md" />}
    </ol>
  );
}

const faceByPhase: Record<SegmentPhase, string> = {
  upcoming: "border-white/35 bg-white/[.04]",
  done: "border-white/85 bg-white/[.04]",
  queued: "track-breathe border-dashed border-white/70 bg-white/[.06]",
  working: "border-white bg-white/[.06] shadow-[0_0_20px_-6px_rgb(255_255_255_/_70%)]",
  review: "border-attention bg-white/[.06]",
  paused: "border-white/85 bg-white/[.06]",
  failed: "border-[oklch(78%_.13_25)] bg-white/[.06]",
  cancelled: "border-white/40 bg-white/[.03]",
};
const fillByPhase: Record<SegmentPhase, string> = {
  upcoming: "bg-white/85",
  done: "bg-white/85",
  queued: "bg-white/40",
  working: "bg-white/45",
  review: "bg-attention",
  paused: "bg-white/30",
  failed: "bg-white/25",
  cancelled: "bg-white/15",
};
const headByPhase: Partial<Record<SegmentPhase, string>> = {
  queued: "bg-white/70",
  working: "bg-white",
  review: "bg-attention",
  paused: "bg-white",
  failed: "bg-[oklch(78%_.13_25)]",
};

function Segment({ runId, index, stage, label, phase, reduceMotion, startedAt, srText, goBack }: {
  runId: number;
  startedAt?: number;
  index: number;
  stage: string;
  label: string;
  phase: SegmentPhase;
  reduceMotion: boolean;
  srText: string[];
  goBack?: { label: string; onSelect: () => void };
}) {
  const key = `arrumo:stage-clock:${runId}:${index}`;
  const clock = useRef<StageClock | undefined>(undefined);
  // Whether this mount started the clock itself, so it may still move back to the agent's start.
  const fresh = useRef(false);
  const loaded = useRef(false);
  if (!loaded.current) {
    loaded.current = true;
    try { clock.current = JSON.parse(localStorage.getItem(key) ?? "null") ?? undefined; } catch {}
    const saved = clock.current;
    clock.current = advanceClock(saved, undefined, phase, stage, Date.now() / 1000, startedAt);
    fresh.current = !saved && clock.current !== undefined;
  }
  function save(next: StageClock | undefined) {
    clock.current = next;
    try {
      if (next) localStorage.setItem(key, JSON.stringify(next));
      else localStorage.removeItem(key);
    } catch {}
  }
  const fill = useMotionValue(fillFor(phase, stage, clock.current, Date.now() / 1000));
  const clip = useTransform(fill, (value) => `inset(0 ${(1 - value) * 100}% 0 0)`);
  // The playhead rides a full-width layer moved by a transform, so it never triggers layout.
  const head = useTransform(fill, (value) => `translateX(calc(${value * 100}% - ${value * 3}px))`);
  const previous = useRef<SegmentPhase | undefined>(undefined);
  const startedAtRef = useRef(startedAt);
  useEffect(() => { startedAtRef.current = startedAt; });
  const [arrived, setArrived] = useState(false);
  // Every fill animation goes through here, so a late working tick can't keep moving a finished stage.
  const motionRef = useRef<{ stop: () => void } | undefined>(undefined);
  function glide(target: number, options?: ValueAnimationTransition<number>) {
    motionRef.current?.stop();
    motionRef.current = undefined;
    if (reduceMotion || !options) fill.set(target);
    else motionRef.current = animate(fill, target, { ...options, onComplete: () => fill.set(target) });
  }

  useEffect(() => {
    const from = previous.current;
    previous.current = phase;
    const now = Date.now() / 1000;
    const next = advanceClock(clock.current, from, phase, stage, now, startedAtRef.current);
    if (next !== clock.current) {
      fresh.current = next !== undefined && next.frozen === undefined && (clock.current === undefined || from === "review");
      save(next);
    }
    if (from !== undefined && from !== phase && phase === "done") setArrived(true);
    const target = fillFor(phase, stage, clock.current, now);
    const duration = from === undefined ? 0 : fillDuration(from, phase);
    // A phase change usually arrives with a large render (a review or the finished video), so the
    // sweep starts just after it rather than losing its first frames to it. Stages that finish
    // together, when the whole run completes, fill one after another from the start.
    glide(target, duration === 0 ? undefined : { duration, delay: 0.2 + (from === "upcoming" && phase === "done" ? index * 0.09 : 0), ease: target < fill.get() ? [0.65, 0, 0.35, 1] : [...ease] });
    // A finished or stopped stage lands on its target even if the sweep is cut short.
    if (phase !== "working") return () => { motionRef.current?.stop(); fill.set(target); };
    // While the agent works, the fill glides from one second's estimate to the next.
    const timer = setInterval(() => {
      glide(fillFor("working", stage, clock.current, Date.now() / 1000), { duration: 1, ease: "linear" });
    }, reduceMotion ? 5000 : 1000);
    return () => { motionRef.current?.stop(); clearInterval(timer); };
    // startedAt is read through a ref: its arrival alone must not count as a phase change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase, stage, key, fill, reduceMotion, index]);

  useEffect(() => {
    if (phase !== "working") return;
    const seeded = seedClock(clock.current, startedAt, fresh.current);
    if (seeded === clock.current) return;
    fresh.current = false;
    save(seeded);
    glide(fillFor("working", stage, seeded, Date.now() / 1000), { duration: 0.7, ease: [...ease] });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [startedAt]);

  const current = phase !== "done" && phase !== "upcoming";
  const face = (hover?: string) => <>
    <span aria-hidden="true" className={cn("relative flex h-[30px] items-center overflow-hidden rounded-md border px-2 text-primary transition-[border-color,box-shadow,background-color] duration-300", faceByPhase[phase], hover && "group-hover:border-white")}>
      <motion.span style={{ clipPath: clip }} className={cn("absolute inset-0 transition-colors duration-300", fillByPhase[phase], hover)}>
        {phase === "working" && !reduceMotion && <span className="track-sheen absolute inset-y-0 start-0 w-1/2" />}
      </motion.span>
      {phase === "paused" && <span className="absolute inset-0 bg-[repeating-linear-gradient(135deg,rgb(255_255_255_/_30%)_0,rgb(255_255_255_/_30%)_4px,transparent_4px,transparent_9px)]" />}
      {phase === "review" && !reduceMotion && <span className="track-glow absolute -inset-px rounded-md" />}
      {phase === "done" && (
        <motion.span className="relative" initial={arrived && !reduceMotion ? { scale: 0.4, opacity: 0 } : false}
          animate={{ scale: 1, opacity: 1 }} transition={{ delay: 0.45, type: "spring", stiffness: 520, damping: 22 }}>
          <Check className="size-4" strokeWidth={3} />
        </motion.span>
      )}
      {phase === "failed" && <TriangleAlert className="relative size-4 text-[oklch(85%_.1_25)]" strokeWidth={2.5} />}
    </span>
    <span className={cn("min-w-0 px-1 text-xs font-bold wrap-anywhere transition-colors duration-300",
      phase === "review" ? "text-attention" : phase === "working" ? "text-white" : "text-white/85")}>{label}</span>
  </>;

  let body: ReactNode = <div className="flex min-w-0 flex-col gap-1.5 pt-1.5">{face()}</div>;
  if (goBack) body = (
    <button type="button" onClick={goBack.onSelect} aria-label={goBack.label} title={goBack.label}
      className="group flex min-w-0 cursor-pointer flex-col gap-1.5 rounded-md pt-1.5 text-start outline-none focus-visible:ring-2 focus-visible:ring-white/80">
      {face("group-hover:bg-white")}
    </button>
  );

  return (
    <li aria-current={current ? "step" : undefined} data-phase={phase} className="relative flex min-w-0 flex-col pb-2.5">
      {body}
      <span className="absolute inset-x-0 bottom-0 h-1.5 border-t border-white/30 bg-[repeating-linear-gradient(to_right,transparent_0,transparent_calc(25%_-_1px),rgb(255_255_255_/_20%)_calc(25%_-_1px),rgb(255_255_255_/_20%)_25%)]" aria-hidden="true" />
      {srText.filter(Boolean).map((text) => <span key={text} className="sr-only">{text}</span>)}
      <AnimatePresence initial={false}>
        {headByPhase[phase] && (
          <motion.span key="head" aria-hidden="true"
            initial={reduceMotion ? false : { opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.4, delay: reduceMotion ? 0 : 0.5, ease: [...ease] }}
            exit={reduceMotion ? undefined : { opacity: 0, transition: { duration: 0.3, delay: 0.5 } }}
            className={cn("pointer-events-none absolute inset-x-0 -top-1 bottom-0 overflow-hidden", phase === "review" && !reduceMotion && "track-head-pulse")}>
            <motion.span style={{ transform: head }} className="absolute inset-0 will-change-transform">
              {/* The box's own fill shows progress, so the playhead is only a tick on the ruler. */}
              <span className={cn("absolute start-0 bottom-0 h-1.5 w-[3px] transition-colors duration-300", headByPhase[phase])} />
            </motion.span>
          </motion.span>
        )}
      </AnimatePresence>
    </li>
  );
}
