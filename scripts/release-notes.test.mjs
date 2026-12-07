import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./release-notes.mjs", import.meta.url));

function repository() {
  const folder = mkdtempSync(join(tmpdir(), "arrumo-notes-"));
  const git = (...args) => execFileSync("git", args, { cwd: folder, encoding: "utf8" });
  git("init", "-q");
  git("config", "user.name", "Test");
  git("config", "user.email", "test@example.com");
  const commit = (subject) => git("commit", "-q", "--allow-empty", "-m", subject);
  commit("chore: start");
  git("tag", "v0.1.0");
  return { folder, git, commit };
}

const notes = (folder, ...args) => execFileSync("node", [script, ...args], { cwd: folder, encoding: "utf8" });

test("notes in release-notes/next join the commits and are removed with the changelog", () => {
  const { folder, commit } = repository();
  commit("feat: Batch of changes (#10)");
  commit("fix(ui): A button fits (#11)");
  commit("docs: Not listed");
  mkdirSync(join(folder, "release-notes/next"), { recursive: true });
  writeFileSync(join(folder, "release-notes/next/.gitkeep"), "");
  writeFileSync(join(folder, "release-notes/next/batch.md"), "feat: The first change (#9)\nfix: A button fits (#11)\n\nnot a subject\n");
  writeFileSync(join(folder, "release-notes/next/other.md"), "perf: Faster renders (#12)\n");

  const printed = notes(folder, "0.1.1");
  assert.equal(
    printed,
    "### New\n\n- Batch of changes (#10)\n- The first change (#9)\n\n### Fixes\n\n- A button fits (#11)\n- Faster renders (#12)\n",
  );
  assert.ok(existsSync(join(folder, "release-notes/next/batch.md")), "printing alone keeps the files");

  notes(folder, "0.1.1", "--changelog");
  assert.ok(!existsSync(join(folder, "release-notes/next/batch.md")));
  assert.ok(!existsSync(join(folder, "release-notes/next/other.md")));
  assert.ok(existsSync(join(folder, "release-notes/next/.gitkeep")));
  const changelog = readFileSync(join(folder, "CHANGELOG.md"), "utf8");
  assert.match(changelog, /^# Changelog\n\nWhat changed in each release of Arrumo AI Video Editor.\n\n## 0\.1\.1 \(\d{4}-\d{2}-\d{2}\)\n\n### New\n/);
});

test("a release without notes or listed commits says so", () => {
  const { folder, commit } = repository();
  commit("ci: Only tooling");
  assert.equal(notes(folder, "0.1.1"), "Maintenance and small improvements.\n");
});

test("a preview's changelog heading says so", () => {
  const { folder, commit } = repository();
  commit("feat: Early (#1)");
  notes(folder, "0.1.1", "--changelog", "--preview");
  assert.match(readFileSync(join(folder, "CHANGELOG.md"), "utf8"), /\n## 0\.1\.1 \(\d{4}-\d{2}-\d{2}, preview\)\n/);
});
