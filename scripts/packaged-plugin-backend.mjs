#!/usr/bin/env node
// Asks the plugin backend a packaged `arrumo-workspaces` bundles (Auto-Dubbing's WebAssembly
// component) questions whose answers are known, to catch what the tests of the source can't: the
// source's tests have no built component, and a change to the runtime that isolates plugin code
// must leave a shipped plugin answering as it did, on every system (docs/testing.md).
//
//   node scripts/packaged-plugin-backend.mjs <arrumo-workspaces>
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";

const fail = (message) => {
  console.error(message);
  process.exit(1);
};
const [programArg] = process.argv.slice(2);
if (!programArg) fail("Usage: node scripts/packaged-plugin-backend.mjs <arrumo-workspaces>");
const program = resolve(programArg);
// Any other program of the package would be started with these arguments, the desktop app included.
if (!basename(program).startsWith("arrumo-workspaces")) fail(`${program} isn't the package's arrumo-workspaces program.`);
if (!existsSync(program)) fail(`${program} doesn't exist.`);

const folder = mkdtempSync(join(tmpdir(), "arrumo-packaged-plugin-"));
const home = join(folder, "home");
mkdirSync(home);
const database = join(folder, "workspaces.sqlite");
// Nothing of the person's own is used: the app's and the agents' folders are new.
const env = {
  ...process.env,
  HOME: home,
  USERPROFILE: home,
  APPDATA: join(home, "roaming"),
  LOCALAPPDATA: join(home, "local"),
  XDG_DATA_HOME: join(home, "data"),
  XDG_CONFIG_HOME: join(home, "config"),
  XDG_CACHE_HOME: join(home, "cache"),
  CLAUDE_CONFIG_DIR: join(home, "claude"),
  CODEX_HOME: join(home, "codex"),
};

function run(args, input) {
  const done = spawnSync(program, [database, ...args], { env, input, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  if (done.error) fail(`${program} didn't start: ${done.error.message}`);
  return done;
}

const plugin = "auto-dubbing";
const created = run(["create", "Studio"]);
if (created.status !== 0) fail(`The workspace wasn't created: ${created.stderr}`);
const actions = run(["plugin-actions"]);
if (actions.status !== 0) fail(`The plugins' actions weren't listed: ${actions.stderr}`);
if (!JSON.parse(actions.stdout).some((action) => action.pluginId === plugin)) fail(`This build doesn't bundle ${plugin}, or it has no action.`);

const subtitles = "﻿8\r\n00:00:00,125 --> 00:00:01,900\r\nHello\r\n\r\n42\r\n00:00:02,000 --> 00:00:03,400\r\nWorld\r\n";
const answered = (result) => ({ ok: true, result });
const cases = [
  ["read-subtitle-cues", { subtitles }, answered({ cues: [{ cue: 1, text: "Hello" }, { cue: 2, text: "World" }] })],
  ["plan-speech", { subtitles }, answered({ segments: [
    { cue: 1, startMillis: 125, endMillis: 1900, text: "Hello" },
    { cue: 2, startMillis: 2000, endMillis: 3400, text: "World" },
  ] })],
  ["assemble-translated-subtitles", { subtitles, translations: [{ cue: 2, text: "Mundo" }, { cue: 1, text: "Olá\namigo" }] },
    answered({ subtitles: "1\n00:00:00,125 --> 00:00:01,900\nOlá\namigo\n\n2\n00:00:02,000 --> 00:00:03,400\nMundo\n\n" })],
  // The plugin's own refusal comes back as an answer, not as a failure of the call.
  ["assemble-translated-subtitles", { subtitles, translations: [{ cue: 1, text: "Olá" }] }, { ok: false, error: "translation_coverage" }],
];
for (const [action, input, expected] of cases) {
  const done = run(["invoke-plugin-action", plugin, action, "1"], JSON.stringify(input));
  if (done.status !== 0) fail(`${plugin} ${action} didn't run: ${done.stderr}`);
  const answer = JSON.parse(done.stdout);
  if (!isDeepStrictEqual(answer, expected)) fail(`${plugin} ${action} answered\n${JSON.stringify(answer)}\ninstead of\n${JSON.stringify(expected)}`);
}

// The limit on what goes in holds in the package too: 64 KiB of JSON.
const large = run(["invoke-plugin-action", plugin, "read-subtitle-cues", "1"], JSON.stringify({ subtitles: "x".repeat(64 * 1024) }));
if (large.status === 0 || !large.stderr.includes("64 KiB")) fail(`${plugin} wasn't refused an input over the size limit: ${(large.stdout || large.stderr).slice(0, 200)}`);

console.log(`${plugin} answered ${cases.length} questions as recorded and refused an input over the limit.`);
