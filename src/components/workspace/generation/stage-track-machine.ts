/** The stage track's state machine. Each stage segment is in one phase, worked out from the run;
 * the track animates only between phases, so any order of updates from the backend lands on the
 * same picture. Kept free of React and the DOM so it can be tested on its own. */

export type RunState = "queued" | "running" | "paused" | "failed" | "cancelled" | "completed";

export type SegmentPhase =
  | "upcoming"
  | "done"
  | "queued" // the stage is next and waits for the agent or the host
  | "working" // the agent is producing this stage
  | "review" // the stage's output waits for a decision
  | "paused"
  | "failed"
  | "cancelled";

export function segmentPhase(index: number, stageIndex: number, runState: RunState, awaitingReview: boolean): SegmentPhase {
  if (runState === "completed" || index < stageIndex) return "done";
  if (index > stageIndex) return "upcoming";
  if (awaitingReview) return "review";
  switch (runState) {
    case "running": return "working";
    case "queued": return "queued";
    case "paused": return "paused";
    case "failed": return "failed";
    case "cancelled": return "cancelled";
  }
}

/** Phases whose fill stays where the stage's clock stopped. */
const frozen = new Set<SegmentPhase>(["paused", "failed", "cancelled"]);

/** How far working fills before the agent answers. The rest fills when the stage is done, so the
 * track never claims to be finished while the agent is still working. */
export const WORKING_CAP = 0.9;

/** Time for each stage to reach half the cap, in seconds. */
const pace: Record<string, number> = {
  script: 40,
  assets: 90,
  preview: 120,
  supplemental_outputs: 60,
  final_render: 120,
  verify_delivery: 40,
};

/** Estimated share of a working stage that is done after `elapsed` seconds. It moves visibly from
 * the first seconds and keeps slowing down without stopping, so a long stage still creeps forward
 * and the fill never reaches the cap. */
export function estimate(stage: string, elapsed: number) {
  const half = pace[stage] ?? 90;
  return WORKING_CAP * (1 - 1 / (1 + Math.max(0, elapsed) / half));
}

/** The elapsed time at which `estimate` gives `progress`, to resume a stopped clock from where it stood. */
export function elapsedFor(stage: string, progress: number) {
  const half = pace[stage] ?? 90;
  const share = Math.min(Math.max(progress, 0), WORKING_CAP * 0.999) / WORKING_CAP;
  return half * (1 / (1 - share) - 1);
}

/** A stage's clock: when it started counting, and the progress it froze at, if it is stopped. */
export type StageClock = { start: number; frozen?: number };

/** Moves a stage's clock into `phase` at time `now` (seconds). Working runs the clock; stopped
 * phases freeze it; review and done no longer need it. Returns the same clock when nothing changes. */
export function advanceClock(clock: StageClock | undefined, phase: SegmentPhase, stage: string, now: number): StageClock | undefined {
  if (phase === "working") {
    if (!clock) return { start: now };
    if (clock.frozen === undefined) return clock;
    return { start: now - elapsedFor(stage, clock.frozen) };
  }
  if (frozen.has(phase)) {
    if (!clock) return phase === "cancelled" ? undefined : { start: now, frozen: 0 };
    if (clock.frozen !== undefined) return clock;
    return { start: clock.start, frozen: estimate(stage, now - clock.start) };
  }
  return clock;
}

/** Where a segment's fill should sit, from 0 to 1. */
export function fillFor(phase: SegmentPhase, stage: string, clock: StageClock | undefined, now: number) {
  switch (phase) {
    case "done":
    case "review":
      return 1;
    case "upcoming":
    case "queued":
      return 0;
    case "working":
      return clock ? estimate(stage, now - clock.start) : 0;
    default:
      return clock?.frozen ?? 0;
  }
}

/** How long the fill takes to reach a new target, in seconds. Working ticks glide linearly from one
 * second to the next; finishing a stage sweeps quickly; going back empties a little slower. */
export function fillDuration(from: SegmentPhase | undefined, to: SegmentPhase) {
  if (from === undefined || from === to) return to === "working" ? 1 : 0;
  if (to === "done" || to === "review") return 0.7;
  if (to === "upcoming") return 0.55;
  return 0.35;
}
