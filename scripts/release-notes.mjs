#!/usr/bin/env node
// Writes the changelog for a release from the Conventional Commits since the release before it:
// new features (`feat`) and fixes (`fix`, `perf`), in plain sentences. Other commits, such as
// docs, CI and tests, are left out.
//
// A squash merge keeps only the pull request's title, so a pull request can add entries in its
// own file in `release-notes/next/`: one Conventional Commit subject per line, read the same way.
// The release that ships them removes those files, since CHANGELOG.md then records them.
//
//   node scripts/release-notes.mjs <version>             prints the notes
//   node scripts/release-notes.mjs <version> --changelog  also adds them to CHANGELOG.md and
//                                                        removes the files in release-notes/next/
//   add --preview to mark the version's changelog heading as a preview (a beta)
//   add --since <tag> to list the commits since that tag. Without it, the notes start at the
//     newest release this commit contains, which on a release branch is not the highest tag
//   add --promote for a stable release made from a beta. It has no commits of its own: its
//     changelog section says which previews it contains, and the printed notes join theirs
//
// Changelog headings are read back by update-history.mjs, so keep their form:
// `## 0.1.24 (2026-12-08)` or `## 0.2.1 (2026-12-20, preview)`.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { compareVersions, insertSection, parseVersion } from "./changelog.mjs";
import { parseChangelog } from "./update-history.mjs";

const NEXT = "release-notes/next";
const NOTHING_LISTED = "Maintenance and small improvements.";

const [version, ...flags] = process.argv.slice(2);
if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) {
  console.error("Give the version, such as 0.2.0.");
  process.exit(1);
}
const flag = (name) => flags.includes(name);
const value = (name) => (flags.includes(name) ? flags[flags.indexOf(name) + 1] : undefined);

const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
const changelog = existsSync("CHANGELOG.md") ? readFileSync("CHANGELOG.md", "utf8") : "";

const pending =
  !flag("--promote") && existsSync(NEXT)
    ? readdirSync(NEXT)
        .filter((name) => name.endsWith(".md"))
        .sort()
        .map((name) => join(NEXT, name))
    : [];

/** `### New` and `### Fixes` built from entries, or the line for a release with neither. */
function grouped(sections) {
  const parts = [];
  if (sections.feat.length) parts.push(`### New\n\n${sections.feat.join("\n")}`);
  if (sections.fix.length) parts.push(`### Fixes\n\n${sections.fix.join("\n")}`);
  return parts.length ? parts.join("\n\n") : NOTHING_LISTED;
}

/** The notes of every preview of this version's cycle, joined, each entry once. */
function previewsJoined() {
  const [major, minor] = parseVersion(version);
  const sections = { feat: [], fix: [] };
  for (const entry of parseChangelog(changelog)) {
    const [entryMajor, entryMinor] = parseVersion(entry.version);
    if (!entry.preview || entryMajor !== major || entryMinor !== minor) continue;
    let section = null;
    for (const line of entry.notes.split("\n")) {
      if (line.startsWith("### ")) section = line === "### New" ? sections.feat : sections.fix;
      else if (section && line.startsWith("- ") && !section.includes(line)) section.push(line);
    }
  }
  return grouped(sections);
}

function commitsAndFiles() {
  const merged = git("tag", "--list", "v*", "--merged", "HEAD")
    .split("\n")
    .filter((tag) => /^v\d+\.\d+\.\d+$/.test(tag) && tag !== `v${version}`)
    .sort((left, right) => compareVersions(right.slice(1), left.slice(1)));
  const previous = value("--since") ?? merged[0];
  if (!previous) return "The first release of Arrumo AI Video Editor.";
  const sections = { feat: [], fix: [] };
  const added = pending.flatMap((file) => readFileSync(file, "utf8").split("\n"));
  for (const line of [...git("log", "--no-merges", "--format=%s", `${previous}..HEAD`).split("\n"), ...added]) {
    const match = /^(feat|fix|perf)(\([^)]*\))?(!)?: (.+)$/.exec(line.trim());
    if (!match) continue;
    const text = match[4].charAt(0).toUpperCase() + match[4].slice(1);
    const entry = `- ${match[3] ? "**Breaking:** " : ""}${text}`;
    const section = sections[match[1] === "feat" ? "feat" : "fix"];
    if (!section.includes(entry)) section.push(entry);
  }
  return grouped(sections);
}

const notes = flag("--promote") ? previewsJoined() : commitsAndFiles();

if (flag("--changelog")) {
  const [major, minor] = parseVersion(version);
  const date = `${new Date().toISOString().slice(0, 10)}${flag("--preview") ? ", preview" : ""}`;
  const recorded = flag("--promote") ? `The ${major}.${minor} previews, now stable.` : notes;
  writeFileSync("CHANGELOG.md", insertSection(changelog, version, `## ${version} (${date})\n\n${recorded}`));
  for (const file of pending) rmSync(file);
}
process.stdout.write(`${notes}\n`);
