import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { HEADING, insertSection, sectionOf, unixLines } from "./changelog.mjs";

const changelog = `${HEADING}\n## 0.3.0 (2026-12-30, preview)\n\n### New\n\n- Next (#9)\n\n## 0.2.2 (2026-12-20, preview)\n\n### Fixes\n\n- Earlier (#8)\n`;

test("a section from a release branch lands in version order", () => {
  const added = insertSection(changelog, "0.2.3", "## 0.2.3 (2026-12-22)\n\nThe 0.2 previews, now stable.\n");
  assert.equal(
    added,
    `${HEADING}\n## 0.3.0 (2026-12-30, preview)\n\n### New\n\n- Next (#9)\n\n## 0.2.3 (2026-12-22)\n\nThe 0.2 previews, now stable.\n\n## 0.2.2 (2026-12-20, preview)\n\n### Fixes\n\n- Earlier (#8)\n`,
  );
  assert.equal(insertSection(added, "0.2.3", "## 0.2.3 (2026-12-22)\n\nThe 0.2 previews, now stable."), added, "adding it twice changes nothing");
  assert.equal(sectionOf(added, "0.2.3"), "## 0.2.3 (2026-12-22)\n\nThe 0.2 previews, now stable.");
  assert.equal(sectionOf(added, "0.2.9"), undefined);
});

test("the newest and the first section go to the ends, and an empty changelog gets its heading", () => {
  assert.match(insertSection(changelog, "0.3.1", "## 0.3.1 (2026-12-31, preview)\n\nMore."), /Editor\.\n\n## 0\.3\.1 /);
  assert.ok(insertSection(changelog, "0.1.0", "## 0.1.0 (2026-11-24)\n\nFirst.").endsWith("## 0.1.0 (2026-11-24)\n\nFirst.\n"));
  assert.equal(insertSection("", "0.1.0", "## 0.1.0 (2026-11-24)\n\nFirst."), `${HEADING}\n## 0.1.0 (2026-11-24)\n\nFirst.\n`);
});

test("a changelog checked out with Windows line ends is read the same", () => {
  const windows = changelog.replaceAll("\n", "\r\n");
  assert.equal(insertSection(windows, "0.2.2", sectionOf(windows, "0.2.2")), changelog);
});

test("rewriting the repository's changelog keeps every byte", () => {
  const real = unixLines(readFileSync(fileURLToPath(new URL("../CHANGELOG.md", import.meta.url)), "utf8"));
  const [, newest] = /^## (\d+\.\d+\.\d+) /m.exec(real);
  assert.equal(insertSection(real, newest, sectionOf(real, newest)), real);
});
