#!/usr/bin/env node
// Prints the update history that goes into latest.json as `history`: every version in
// CHANGELOG.md with its own notes, newest first. The update dialog shows the entries between the
// installed version and the new one, so someone who skipped releases still sees what each changed.
// Copies installed before the dialog read it ignore the field and keep showing `notes`.
//
//   node scripts/update-history.mjs [CHANGELOG.md] [latest.json]
//
// With a manifest, prints that manifest with `history` added; otherwise prints the history alone.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** The newest entries kept, and the most text they may hold, so the manifest stays small. */
export const MAXIMUM_ENTRIES = 60;
export const MAXIMUM_BYTES = 64 * 1024;

const HEADING = /^## (\d+\.\d+\.\d+) \((\d{4}-\d{2}-\d{2})(, preview)?\)$/;

/** Every version section of a changelog, newest first as written. */
export function parseChangelog(text) {
  const entries = [];
  let current = null;
  for (const line of text.replaceAll("\r\n", "\n").split("\n")) {
    if (line.startsWith("## ")) {
      const match = HEADING.exec(line.trimEnd());
      if (!match) throw new Error(`Changelog heading not in the form "## 0.1.24 (2026-12-08)" or "## 0.2.1 (2026-12-20, preview)": ${line}`);
      current = { version: match[1], date: match[2], preview: Boolean(match[3]), lines: [] };
      entries.push(current);
    } else if (current) {
      current.lines.push(line);
    }
  }
  return entries.map(({ lines, ...entry }) => ({ ...entry, notes: lines.join("\n").trim() }));
}

/** The newest entries that fit the limits. */
export function capHistory(entries) {
  const kept = [];
  let bytes = 2;
  for (const entry of entries.slice(0, MAXIMUM_ENTRIES)) {
    bytes += Buffer.byteLength(JSON.stringify(entry)) + 1;
    if (bytes > MAXIMUM_BYTES) break;
    kept.push(entry);
  }
  return kept;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const [changelog = "CHANGELOG.md", manifest] = process.argv.slice(2);
  const history = capHistory(parseChangelog(readFileSync(changelog, "utf8")));
  const output = manifest ? { ...JSON.parse(readFileSync(manifest, "utf8")), history } : history;
  process.stdout.write(`${JSON.stringify(output, null, 2)}\n`);
}
