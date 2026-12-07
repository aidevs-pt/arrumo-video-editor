#!/usr/bin/env node
// Keeps CHANGELOG.md in version order when sections arrive from more than one branch: betas are
// written on main, stable releases on their release branch and then copied back to main.
//
//   node scripts/changelog.mjs forward <other CHANGELOG.md> <version>
//     copies that version's section from the other changelog into ./CHANGELOG.md
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const HEADING = "# Changelog\n\nWhat changed in each release of Arrumo AI Video Editor.\n";
const SECTION = /^## (\d+)\.(\d+)\.(\d+) \(/;

export const parseVersion = (version) => version.split(".").map(Number);
export const compareVersions = (left, right) => {
  const [a, b] = [parseVersion(left), parseVersion(right)];
  return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
};

/** A Windows checkout can give the file CRLF line ends; the scripts read and write LF. */
export const unixLines = (text) => text.replaceAll("\r\n", "\n");

/** The changelog's sections as written, each from its `## ` heading to the next one. */
function sections(text) {
  const found = [];
  for (const line of unixLines(text).replace(HEADING, "").trim().split("\n")) {
    const match = SECTION.exec(line);
    if (match) found.push({ version: match.slice(1, 4).join("."), lines: [line] });
    else if (found.length) found.at(-1).lines.push(line);
  }
  return found.map(({ version, lines }) => ({ version, text: lines.join("\n").trim() }));
}

/** One version's section, heading included, or undefined. */
export function sectionOf(text, version) {
  return sections(text).find((section) => section.version === version)?.text;
}

/** The changelog with a section added in version order, newest first; an existing one is replaced. */
export function insertSection(text, version, section) {
  const kept = sections(text).filter((existing) => existing.version !== version);
  const at = kept.findIndex((existing) => compareVersions(existing.version, version) < 0);
  kept.splice(at === -1 ? kept.length : at, 0, { version, text: section.trim() });
  return `${HEADING}\n${kept.map((existing) => existing.text).join("\n\n")}\n`;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const [command, source, version] = process.argv.slice(2);
  if (command !== "forward" || !source || !version) {
    console.error("Usage: node scripts/changelog.mjs forward <other CHANGELOG.md> <version>");
    process.exit(1);
  }
  const section = sectionOf(readFileSync(source, "utf8"), version);
  if (!section) {
    console.error(`${source} has no section for ${version}.`);
    process.exit(1);
  }
  const existing = existsSync("CHANGELOG.md") ? readFileSync("CHANGELOG.md", "utf8") : "";
  writeFileSync("CHANGELOG.md", insertSection(existing, version, section));
}
