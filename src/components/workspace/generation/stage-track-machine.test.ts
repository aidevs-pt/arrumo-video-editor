import assert from "node:assert/strict";
import test from "node:test";
import { advanceClock, seedClock, elapsedFor, estimate, fillDuration, fillFor, segmentPhase, WORKING_CAP, type RunState } from "./stage-track-machine.ts";

test("each run state maps to one phase for the current stage", () => {
  const expected: Record<RunState, string> = {
    queued: "queued", running: "working", paused: "paused", failed: "failed", cancelled: "cancelled", completed: "done",
  };
  for (const [state, phase] of Object.entries(expected)) assert.equal(segmentPhase(2, 2, state as RunState, false), phase);
});

test("stages before the current one are done and after it upcoming", () => {
  assert.equal(segmentPhase(0, 2, "running", false), "done");
  assert.equal(segmentPhase(4, 2, "running", false), "upcoming");
  assert.equal(segmentPhase(4, 2, "completed", false), "done");
});

test("a pending review wins over a live run state", () => {
  for (const state of ["queued", "running", "paused"] as RunState[]) assert.equal(segmentPhase(1, 1, state, true), "review");
});

test("the estimate rises, slows down and never reaches the cap", () => {
  let previous = 0;
  let step = Infinity;
  for (let seconds = 10; seconds <= 3600; seconds += 10) {
    const value = estimate("assets", seconds);
    assert.ok(value > previous, `rises at ${seconds}s`);
    assert.ok(value - previous <= step + 1e-12, `slows at ${seconds}s`);
    assert.ok(value < WORKING_CAP);
    step = value - previous;
    previous = value;
  }
  assert.equal(estimate("script", -5), 0);
});

test("elapsedFor inverts the estimate", () => {
  for (const seconds of [0, 5, 60, 300]) assert.ok(Math.abs(elapsedFor("preview", estimate("preview", seconds)) - seconds) < 1e-6);
  assert.ok(Number.isFinite(elapsedFor("preview", 1)));
});

test("pausing freezes the fill and resuming continues from it", () => {
  let clock = advanceClock(undefined, undefined, "working", "script", 1000);
  assert.deepEqual(clock, { start: 1000 });
  const before = fillFor("working", "script", clock, 1030);
  clock = advanceClock(clock, "working", "paused", "script", 1030);
  assert.equal(clock?.frozen, before);
  assert.equal(fillFor("paused", "script", clock, 5000), before, "a paused fill does not move");
  clock = advanceClock(clock, "paused", "working", "script", 5000);
  assert.ok(Math.abs(fillFor("working", "script", clock, 5000) - before) < 1e-9, "resumes where it stopped");
  assert.ok(fillFor("working", "script", clock, 5010) > before);
});

test("resuming or retrying through queued shows the frozen value, never zero", () => {
  let clock = advanceClock(undefined, undefined, "working", "assets", 0);
  clock = advanceClock(clock, "working", "failed", "assets", 120);
  const frozen = clock?.frozen ?? 0;
  clock = advanceClock(clock, "failed", "queued", "assets", 200);
  assert.equal(fillFor("queued", "assets", clock, 300), frozen);
  clock = advanceClock(clock, "queued", "working", "assets", 300);
  assert.ok(Math.abs(fillFor("working", "assets", clock, 300) - frozen) < 1e-9);
  assert.equal(fillFor("queued", "assets", undefined, 0), 0, "a stage that never ran is empty");
});

test("a running stage that falls back to queued freezes", () => {
  const clock = advanceClock({ start: 0 }, "working", "queued", "script", 40);
  assert.ok((clock?.frozen ?? 0) > 0);
});

test("asking for changes starts a new round from empty", () => {
  let clock = advanceClock(undefined, undefined, "working", "script", 0);
  clock = advanceClock(clock, "working", "review", "script", 3600);
  clock = advanceClock(clock, "review", "working", "script", 7200);
  assert.deepEqual(clock, { start: 7200 });
  assert.equal(fillFor("working", "script", clock, 7200), 0);
});

test("upcoming and done drop the clock, so going back starts over", () => {
  assert.equal(advanceClock({ start: 0, frozen: 0.5 }, "paused", "upcoming", "preview", 10), undefined);
  assert.equal(advanceClock({ start: 0 }, "review", "done", "preview", 10), undefined);
});

test("a fresh clock starts at the agent's start time and moves back once it is known", () => {
  assert.deepEqual(advanceClock(undefined, undefined, "working", "assets", 1000, 400), { start: 400 });
  assert.deepEqual(advanceClock(undefined, undefined, "working", "assets", 1000, 5000), { start: 1000 }, "never starts in the future");
  assert.deepEqual(seedClock({ start: 1000 }, 400, true), { start: 400 });
  const resumed = { start: 900 };
  assert.equal(seedClock(resumed, 400, false), resumed, "a resumed clock keeps its start");
  const stopped = { start: 1000, frozen: 0.2 };
  assert.equal(seedClock(stopped, 400, true), stopped);
});

test("a failure freezes the fill; a run that fails before starting shows none", () => {
  const running = advanceClock(undefined, undefined, "working", "assets", 0);
  const failed = advanceClock(running, "working", "failed", "assets", 90);
  assert.ok((failed?.frozen ?? 0) > 0);
  assert.equal(fillFor("failed", "assets", advanceClock(undefined, undefined, "failed", "assets", 0), 10), 0);
  assert.equal(advanceClock(undefined, undefined, "cancelled", "assets", 0), undefined);
});

test("failed and cancelled win over a pending review", () => {
  assert.equal(segmentPhase(1, 1, "failed", true), "failed");
  assert.equal(segmentPhase(1, 1, "cancelled", true), "cancelled");
});

test("unchanged phases keep the same clock object", () => {
  const clock = { start: 5 };
  assert.equal(advanceClock(clock, "working", "working", "script", 50), clock);
  const stopped = { start: 5, frozen: 0.3 };
  assert.equal(advanceClock(stopped, "failed", "failed", "script", 50), stopped);
  assert.equal(advanceClock(stopped, "failed", "review", "script", 50), stopped);
});

test("review and done fill fully, upcoming and queued are empty", () => {
  assert.equal(fillFor("review", "script", undefined, 0), 1);
  assert.equal(fillFor("done", "script", undefined, 0), 1);
  assert.equal(fillFor("upcoming", "script", { start: 0 }, 99), 0);
  assert.equal(fillFor("queued", "script", undefined, 99), 0);
});

test("durations: ticks glide, finishing sweeps, going back empties", () => {
  assert.equal(fillDuration("working", "working"), 1);
  assert.equal(fillDuration("working", "review"), 0.7);
  assert.equal(fillDuration("review", "done"), 0.7);
  assert.equal(fillDuration("done", "upcoming"), 0.6);
  assert.equal(fillDuration("review", "working"), 0.6, "a new round rewinds");
  assert.equal(fillDuration(undefined, "done"), 0);
});
