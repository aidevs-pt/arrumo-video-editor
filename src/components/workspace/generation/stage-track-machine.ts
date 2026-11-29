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
  // A stopped run can still carry the review it stopped at; the stop is what matters now.
  if (runState === "failed" || runState === "cancelled") return runState;
  if (awaitingReview) return "review";
  switch (runState) {
    case "running": return "working";
    case "queued": return "queued";
    case "paused": return "paused";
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

/** Moves a stage's clock from phase `from` into `to` at time `now` (seconds):
 * - working runs the clock: a fresh one starts at `startedAt` (the agent's own start, when known)
 *   or now; a stopped one resumes from where it froze; coming back from review starts a new round.
 * - paused, failed, cancelled and queued freeze a running clock; queued keeps a frozen one.
 * - upcoming and done drop it, so a stage that runs again later starts over.
 * - review keeps it, ready to start a new round if changes are asked for.
 * Returns the same clock when nothing changes. */
export function advanceClock(clock: StageClock | undefined, from: SegmentPhase | undefined, to: SegmentPhase, stage: string, now: number, startedAt?: number): StageClock | undefined {
  if (to === "upcoming" || to === "done") return undefined;
  if (to === "working") {
    if (!clock || from === "review") return { start: Math.min(startedAt ?? now, now) };
    if (clock.frozen === undefined) return clock;
    return { start: now - elapsedFor(stage, clock.frozen) };
  }
  if (to === "review") return clock;
  if (!clock) return to === "queued" || to === "cancelled" ? undefined : { start: now, frozen: 0 };
  if (clock.frozen !== undefined) return clock;
  return { start: clock.start, frozen: estimate(stage, now - clock.start) };
}

/** A fresh clock may start before the agent's start time is known; once it is, the clock moves back
 * to it. A clock that was frozen and resumed keeps its own start, so the fill never jumps ahead. */
export function seedClock(clock: StageClock | undefined, startedAt: number | undefined, fresh: boolean): StageClock | undefined {
  if (!clock || !fresh || startedAt === undefined || clock.frozen !== undefined || startedAt >= clock.start) return clock;
  return { start: startedAt };
}

/** Where a segment's fill should sit, from 0 to 1. */
export function fillFor(phase: SegmentPhase, stage: string, clock: StageClock | undefined, now: number) {
  switch (phase) {
    case "done":
    case "review":
      return 1;
    case "upcoming":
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
  if (to === "upcoming" || (to === "working" && (from === "review" || from === "done"))) return 0.6;
  return 0.35;
}
