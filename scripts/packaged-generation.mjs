#!/usr/bin/env node
// Takes a short video from its brief to verified delivery through a packaged `arrumo-workspaces`,
// to catch what the tests of the source can't: a program missing from the package, a wrong path,
// a helper that doesn't start. The FFmpeg used is the one packaged beside the program. A stand-in
// for an agent's program, from that agent's plugin repository, is first on the PATH; it gets its
// answers from the mock agent of the generation tests, so no account is needed (docs/testing.md).
//
//   node scripts/packaged-generation.mjs <arrumo-workspaces> <agent-plugin-id> <stand-in-folder> <mock-agent> [scenario.json]
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const fail = (message) => {
  console.error(message);
  process.exit(1);
};
const [programArg, agent, standInArg, answersArg, scenarioArg] = process.argv.slice(2);
if (!answersArg) fail("Usage: node scripts/packaged-generation.mjs <arrumo-workspaces> <agent-plugin-id> <stand-in-folder> <mock-agent> [scenario.json]");
const program = resolve(programArg);
// Any other program of the package would be started with these arguments, the desktop app included.
if (!basename(program).startsWith("arrumo-workspaces")) fail(`${program} isn't the package's arrumo-workspaces program.`);
const standIn = resolve(standInArg);
const answers = resolve(answersArg);
const scenario = resolve(scenarioArg ?? join(dirname(fileURLToPath(import.meta.url)), "../crates/workspaces/tests/fixtures/scenarios/short.json"));
// The package names its media tools after the program: arrumo-workspaces-beta.exe has
// arrumo-ffmpeg-beta.exe beside it. A missing one must fail here, not fall back to the PATH.
const beside = (tool) => join(dirname(program), basename(program).replace("arrumo-workspaces", `arrumo-${tool}`));
const ffmpeg = beside("ffmpeg");
const ffprobe = beside("ffprobe");
for (const path of [program, ffmpeg, ffprobe, answers, scenario]) if (!existsSync(path)) fail(`${path} doesn't exist.`);
if (!existsSync(standIn) || readdirSync(standIn).length === 0) fail(`${standIn} holds no stand-in program.`);

const folder = mkdtempSync(join(tmpdir(), "arrumo-packaged-"));
const home = join(folder, "home");
mkdirSync(home);
const database = join(folder, "workspaces.sqlite");
const asked = join(folder, "asked.log");
// Nothing of the person's own is used: the app's and the agents' folders are new, and the media
// tools are the packaged ones, whatever the surrounding job points at.
const { ARRUMO_FFMPEG: _ffmpeg, ARRUMO_FFPROBE: _ffprobe, ...inherited } = process.env;
const env = {
  ...inherited,
  PATH: [standIn, process.env.PATH].join(delimiter),
  HOME: home,
  USERPROFILE: home,
  APPDATA: join(home, "roaming"),
  LOCALAPPDATA: join(home, "local"),
  XDG_DATA_HOME: join(home, "data"),
  XDG_CONFIG_HOME: join(home, "config"),
  XDG_CACHE_HOME: join(home, "cache"),
  CLAUDE_CONFIG_DIR: join(home, "claude"),
  CODEX_HOME: join(home, "codex"),
  ARRUMO_STAND_IN_ANSWERS: answers,
  ARRUMO_MOCK_SCENARIO: scenario,
  ARRUMO_MOCK_LOG: asked,
};

function run(args, input) {
  const done = spawnSync(program, [database, ...args], { env, input, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (done.error) fail(`${program} didn't start: ${done.error.message}`);
  return done;
}

/** One tool call over MCP: its structured result, or the reason it failed. */
function ask(tool, args) {
  const messages = [
    { jsonrpc: "2.0", id: 0, method: "initialize", params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "packaged-check", version: "1" } } },
    { jsonrpc: "2.0", method: "notifications/initialized" },
    { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: tool, arguments: args } },
  ];
  const done = run(["mcp"], messages.map((message) => `${JSON.stringify(message)}\n`).join(""));
  const answer = done.stdout
    .split("\n")
    .flatMap((line) => {
      try {
        return [JSON.parse(line)];
      } catch {
        return [];
      }
    })
    .find((message) => message.id === 1);
  if (!answer) return { failure: `${tool} gave no answer: ${done.stderr}` };
  if (answer.error || answer.result.isError) return { failure: `${tool} failed: ${answer.result?.content?.[0]?.text ?? JSON.stringify(answer)}` };
  return { result: answer.result.structuredContent };
}

/** A tool call that must succeed. When a step of the video fails, the run's activity says why. */
let failedRun;
function call(tool, args) {
  const { result, failure } = ask(tool, args);
  if (!failure) return result;
  const events = failedRun ? (ask("get_generation_activity", failedRun).result?.events ?? []) : [];
  const reasons = events.filter((event) => event.detail).slice(-4).map((event) => `  ${event.stage ?? "run"}: ${event.detail}`);
  // What the agent's program printed, when the step failed in it.
  const newest = failedRun ? ask("list_agent_logs", failedRun).result?.logs?.[0] : undefined;
  const log = newest ? ask("get_agent_log", { workspaceId: failedRun.workspaceId, logId: newest.id }).result?.log : undefined;
  const printed = log ? [`The agent's program ended with ${log.exitCode}:`, `  ${String(log.errors ?? "").trim().slice(-1500) || "(it printed no error)"}`] : [];
  fail([failure, ...(reasons.length ? ["The run's last activity:", ...reasons] : []), ...printed].join("\n"));
}

const workspaceId = 1;
const created = run(["create", "Studio"]);
if (created.status !== 0) fail(`The workspace wasn't created: ${created.stderr}`);
const plugins = call("list_agent_plugins", {}).plugins.map((plugin) => plugin.id);
if (!plugins.includes(agent)) fail(`This build doesn't bundle ${agent}: it has ${plugins.join(", ")}`);
call("set_agent_provider", { pluginId: agent });

const clip = join(folder, "clip.mp4");
const made = spawnSync(ffmpeg, ["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=8", "-f", "lavfi", "-i", "sine=frequency=440:duration=8", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", clip], { encoding: "utf8" });
if (made.status !== 0) fail(`The packaged FFmpeg couldn't make the test clip: ${made.error?.message ?? made.stderr}`);
const source = call("import_workspace_asset", { workspaceId, source: clip }).asset.id;
const draft = call("create_video_draft", { workspaceId, settings: { title: "Short", intent: "A short clip about a test pattern.", source_ids: [source] } }).draft.id;
const runId = call("enqueue_video_draft", { workspaceId, draftId: draft, requestKey: "short", options: {} }).run.id;
failedRun = { workspaceId, runId };
const step = (tool) => call(tool, { workspaceId, runId });
function approve(stage) {
  const progress = step("get_production_progress").progress;
  if (progress.stage_index !== stage || progress.pending_review_id == null) fail(`Stage ${stage} isn't waiting for review: ${JSON.stringify(progress)}`);
  call("review_production_result", { workspaceId, runId, resultId: progress.pending_review_id, decision: "approved", notes: "" });
}

step("process_script_stage"); approve(0);
step("process_asset_plan"); approve(1);
step("process_preview_edit"); approve(2);
step("process_media_stage");
const subtitles = join(folder, "subtitles.srt");
writeFileSync(subtitles, "1\n00:00:00,000 --> 00:00:03,000\nA test pattern.\n\n2\n00:00:03,000 --> 00:00:05,500\nWith a steady tone.\n");
const formats = step("get_generation_run").run.snapshot.formats.map((entry) => entry.format);
for (const format of formats) call("import_delivery_subtitles", { workspaceId, runId, formatId: format.id, source: subtitles });
step("process_media_stage");
const state = step("get_generation_run").run.state;
if (state !== "completed") fail(`The video ended as ${state}, not completed.`);

function find(dir, name) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => entry.isDirectory() ? find(join(dir, entry.name), name) : entry.name === name ? [join(dir, entry.name)] : []);
}
const outputs = step("get_completed_video").video.delivery.verified_outputs;
if (outputs.length !== formats.length) fail(`${outputs.length} verified outputs for ${formats.length} formats.`);
for (const format of formats) {
  const output = outputs.find((entry) => entry.format_id === format.id);
  const file = find(folder, output.video).find((path) => path.includes("deliveries"));
  if (!file) fail(`No delivered file for format ${format.id}.`);
  const probed = JSON.parse(spawnSync(ffprobe, ["-v", "error", "-show_streams", "-show_format", "-of", "json", file], { encoding: "utf8" }).stdout);
  const picture = probed.streams.find((stream) => stream.codec_type === "video");
  const seconds = Number(probed.format.duration);
  if (picture?.width !== format.width || picture?.height !== format.height) fail(`${file} is ${picture?.width}x${picture?.height}, not ${format.width}x${format.height}.`);
  if (!probed.streams.some((stream) => stream.codec_type === "audio")) fail(`${file} has no sound.`);
  if (Math.abs(seconds - 6) > 0.2) fail(`${file} lasts ${seconds} s, not 6 s.`);
  console.log(`${format.width}x${format.height}: ${seconds.toFixed(2)} s, ${output.subtitle_cues} subtitle cues`);
}
// Only the stand-in writes this file, so it shows that the stand-in is what the app found and ran.
const questions = existsSync(asked) ? readFileSync(asked, "utf8").trim().split(/\r?\n/) : [];
if (questions.join(" ") !== "sections placements cuts") fail(`The stand-in for ${agent} was asked "${questions.join(" ")}", not for the script, the plan and the cut.`);
console.log(`A short video went from brief to verified delivery with the stand-in for ${agent}.`);
