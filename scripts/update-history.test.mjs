import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { MAXIMUM_BYTES, MAXIMUM_ENTRIES, capHistory, parseChangelog } from "./update-history.mjs";

const changelog = `# Changelog

What changed in each release of Arrumo AI Video Editor.

## 0.2.3 (2026-12-22)

The 0.2 previews, now stable.

## 0.2.1 (2026-12-20, preview)

### New

- A timeline (#300)

## 0.1.24 (2026-12-08)

### Fixes

- Notes for every version (#263)
`;

test("each version keeps its own notes, date and preview mark", () => {
  assert.deepEqual(parseChangelog(changelog), [
    { version: "0.2.3", date: "2026-12-22", preview: false, notes: "The 0.2 previews, now stable." },
    { version: "0.2.1", date: "2026-12-20", preview: true, notes: "### New\n\n- A timeline (#300)" },
    { version: "0.1.24", date: "2026-12-08", preview: false, notes: "### Fixes\n\n- Notes for every version (#263)" },
  ]);
});

test("a heading in another form stops the release instead of being skipped", () => {
  assert.throws(() => parseChangelog("## 0.2.1 (2026-12-20, beta)\n\n- x\n"), /Changelog heading/);
  assert.throws(() => parseChangelog("## Unreleased\n"), /Changelog heading/);
});

test("the history keeps the newest entries within its limits", () => {
  const many = Array.from({ length: MAXIMUM_ENTRIES + 5 }, (_, index) => ({
    version: `0.1.${MAXIMUM_ENTRIES + 5 - index}`,
    date: "2026-12-08",
    preview: false,
    notes: "- A fix",
  }));
  const capped = capHistory(many);
  assert.equal(capped.length, MAXIMUM_ENTRIES);
  assert.equal(capped[0].version, many[0].version);

  const long = many.map((entry) => ({ ...entry, notes: "x".repeat(10_000) }));
  const fitted = capHistory(long);
  assert.ok(fitted.length < 7 && fitted.length > 0);
  assert.ok(Buffer.byteLength(JSON.stringify(fitted)) <= MAXIMUM_BYTES);
});

test("a manifest gains the history and keeps every other field", () => {
  const folder = mkdtempSync(join(tmpdir(), "arrumo-history-"));
  writeFileSync(join(folder, "CHANGELOG.md"), changelog);
  const manifest = { version: "0.2.3", notes: "Notes", pub_date: "2026-12-22T10:00:00Z", platforms: { "linux-x86_64": { url: "https://example.com/a", signature: "s" } } };
  writeFileSync(join(folder, "latest.json"), JSON.stringify(manifest));
  const script = fileURLToPath(new URL("./update-history.mjs", import.meta.url));
  const output = JSON.parse(execFileSync("node", [script, "CHANGELOG.md", "latest.json"], { cwd: folder, encoding: "utf8" }));
  assert.deepEqual({ ...output, history: undefined }, { ...manifest, history: undefined });
  assert.deepEqual(output.history.map((entry) => entry.version), ["0.2.3", "0.2.1", "0.1.24"]);
});

test("the repository's changelog parses", () => {
  const text = readFileSync(new URL("../CHANGELOG.md", import.meta.url), "utf8");
  const entries = parseChangelog(text);
  assert.ok(entries.length > 20);
  assert.ok(entries.find((entry) => entry.version === "0.1.7").preview);
  assert.ok(!entries.find((entry) => entry.version === "0.1.8").preview);
});
