#!/usr/bin/env node
// Writes the changelog for a release from the Conventional Commits since the previous tag:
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
//   add --preview to mark the version's changelog heading as a preview (a pre-release)
//
// Changelog headings are read back by update-history.mjs, so keep their form:
// `## 0.1.24 (2026-12-08)` or `## 0.2.1 (2026-12-20, preview)`.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const NEXT = "release-notes/next";

const [version, ...flags] = process.argv.slice(2);
if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) {
  console.error("Give the version, such as 0.2.0.");
  process.exit(1);
}

const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
const tags = git("tag", "--list", "v*", "--sort=-v:refname").split("\n").filter((tag) => tag && tag !== `v${version}`);
const previous = tags[0];

const pending = existsSync(NEXT)
  ? readdirSync(NEXT)
      .filter((name) => name.endsWith(".md"))
      .sort()
      .map((name) => join(NEXT, name))
  : [];

let notes;
if (!previous) {
  notes = "The first release of Arrumo AI Video Editor.";
} else {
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
  const parts = [];
  if (sections.feat.length) parts.push(`### New\n\n${sections.feat.join("\n")}`);
  if (sections.fix.length) parts.push(`### Fixes\n\n${sections.fix.join("\n")}`);
  notes = parts.length ? parts.join("\n\n") : "Maintenance and small improvements.";
}

if (flags.includes("--changelog")) {
  const date = `${new Date().toISOString().slice(0, 10)}${flags.includes("--preview") ? ", preview" : ""}`;
  const heading = "# Changelog\n\nWhat changed in each release of Arrumo AI Video Editor.\n";
  const existing = existsSync("CHANGELOG.md") ? readFileSync("CHANGELOG.md", "utf8").replace(heading, "").trimStart() : "";
  writeFileSync("CHANGELOG.md", `${heading}\n## ${version} (${date})\n\n${notes}\n${existing ? `\n${existing}` : ""}`);
  for (const file of pending) rmSync(file);
}
process.stdout.write(`${notes}\n`);
