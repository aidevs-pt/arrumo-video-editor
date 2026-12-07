import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { planRelease } from "./release-plan.mjs";

const scripts = fileURLToPath(new URL(".", import.meta.url));

/** Stable 0.1.24 on main, as when channels start. */
const start = { tags: ["0.1.23", "0.1.24"], onMain: ["0.1.23", "0.1.24"], previews: [], branches: [] };
/** Betas 0.2.0 to 0.2.2 after stable 0.1.25 on release/0.1. */
const midCycle = {
  tags: ["0.1.24", "0.1.25", "0.2.0", "0.2.1", "0.2.2"],
  onMain: ["0.1.24", "0.2.0", "0.2.1", "0.2.2"],
  previews: ["0.2.0", "0.2.1", "0.2.2"],
  branches: ["0.1"],
};
/** The 0.2 cycle promoted to stable 0.2.3. */
const promoted = { ...midCycle, tags: [...midCycle.tags, "0.2.3"], branches: ["0.1", "0.2"] };

const version = (input, facts) => planRelease(input, facts).version;

test("betas count up inside a cycle and start the next one after a stable", () => {
  assert.equal(version({ channel: "beta" }, start), "0.2.0");
  assert.equal(version({ channel: "beta" }, midCycle), "0.2.3");
  assert.equal(version({ channel: "beta" }, promoted), "0.3.0");
  assert.equal(version({ channel: "beta", version: "major" }, midCycle), "1.0.0");
});

test("a cycle counts as finished from its release branch alone", () => {
  const branched = { ...midCycle, branches: ["0.1", "0.2"] };
  assert.equal(version({ channel: "beta" }, branched), "0.3.0");
});

test("promoting a beta takes the next free patch on a new release branch", () => {
  assert.deepEqual(planRelease({ channel: "stable", promote: "0.2.2" }, midCycle), {
    version: "0.2.3",
    kind: "promote",
    ref: "v0.2.2",
    branch: "release/0.2",
    createBranch: true,
  });
  // An earlier beta can be promoted when the newest is bad; the number still passes every beta.
  const earlier = planRelease({ channel: "stable", promote: "0.2.1" }, midCycle);
  assert.deepEqual([earlier.version, earlier.ref], ["0.2.3", "v0.2.1"]);
});

test("hot-fixes continue the current stable line only", () => {
  assert.equal(version({ channel: "stable", hotfix: "release/0.1" }, { ...start, branches: ["0.1"] }), "0.1.25");
  assert.equal(version({ channel: "stable", hotfix: "release/0.1" }, midCycle), "0.1.26");
  assert.equal(version({ channel: "stable", hotfix: "release/0.2" }, promoted), "0.2.4");
  assert.throws(() => planRelease({ channel: "stable", hotfix: "release/0.1" }, promoted), /Only the current stable line, release\/0\.2/);
  assert.throws(() => planRelease({ channel: "stable", hotfix: "release/0.3" }, promoted), /does not exist/);
});

test("requests that would break the scheme are refused", () => {
  assert.throws(() => planRelease({ channel: "stable", promote: "0.2.2" }, promoted), /already has a stable release/);
  assert.throws(() => planRelease({ channel: "stable", promote: "0.1.24" }, midCycle), /not a beta/);
  assert.throws(() => planRelease({ channel: "stable", promote: "0.2.3" }, promoted), /not a beta/);
  assert.throws(() => planRelease({ channel: "stable" }, midCycle), /Give --channel/);
  assert.throws(() => planRelease({ channel: "beta", promote: "0.2.2" }, midCycle), /cut from main/);
  assert.throws(() => planRelease({ channel: "stable", promote: "0.2.2", hotfix: "release/0.1" }, midCycle), /not both/);
});

test("an exact version must stay above its line and inside it", () => {
  assert.equal(version({ channel: "beta", version: "0.4.0" }, midCycle), "0.4.0");
  assert.throws(() => planRelease({ channel: "beta", version: "0.2.2" }, midCycle), /not higher than 0\.2\.2/);
  assert.equal(version({ channel: "stable", promote: "0.2.2", version: "0.2.9" }, midCycle), "0.2.9");
  assert.throws(() => planRelease({ channel: "stable", promote: "0.2.2", version: "0.3.0" }, midCycle), /outside the 0\.2 line/);
  assert.throws(() => planRelease({ channel: "stable", hotfix: "release/0.2", version: "0.2.3" }, promoted), /not higher than 0\.2\.3/);
  assert.throws(() => planRelease({ channel: "beta", version: "soon" }, midCycle), /not a version/);
});

/** A repository driven through the whole sequence with the real scripts, as the workflow does. */
function repository() {
  const folder = mkdtempSync(join(tmpdir(), "arrumo-plan-"));
  const git = (...args) => execFileSync("git", args, { cwd: folder, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "main");
  git("config", "user.name", "Test");
  git("config", "user.email", "test@example.com");
  const node = (script, ...args) => execFileSync("node", [join(scripts, script), ...args], { cwd: folder, encoding: "utf8" });
  const commit = (subject) => git("commit", "-q", "--allow-empty", "-m", subject);
  const plan = (...args) => JSON.parse(node("release-plan.mjs", "--main", "main", ...args));
  /** Plans and makes a release the way the workflow's prepare job does; returns its plan and notes. */
  const release = (...args) => {
    const made = plan(...args);
    if (made.createBranch) git("switch", "-q", "-c", made.branch, made.ref);
    else git("switch", "-q", made.branch);
    const kind = made.kind === "beta" ? ["--preview"] : made.kind === "promote" ? ["--promote"] : [];
    const notes = node("release-notes.mjs", made.version, "--changelog", ...kind, ...(made.since ? ["--since", made.since] : []));
    git("add", "-A");
    git("commit", "-q", "-m", `chore(release): v${made.version}`);
    git("tag", `v${made.version}`);
    if (made.kind !== "beta") {
      writeFileSync(join(folder, "stable-changelog.md"), readFileSync(join(folder, "CHANGELOG.md"), "utf8"));
      git("switch", "-q", "main");
      node("changelog.mjs", "forward", "stable-changelog.md", made.version);
      git("add", "CHANGELOG.md");
      git("commit", "-q", "-m", `docs(changelog): record v${made.version}`);
    }
    git("switch", "-q", "main");
    return { ...made, notes };
  };
  writeFileSync(join(folder, "CHANGELOG.md"), "# Changelog\n\nWhat changed in each release of Arrumo AI Video Editor.\n\n## 0.1.24 (2026-12-07)\n\n### Fixes\n\n- Earlier (#1)\n");
  writeFileSync(join(folder, ".gitignore"), "stable-changelog.md\n");
  git("add", "-A");
  commit("chore(release): v0.1.24");
  git("tag", "v0.1.24");
  return { folder, git, commit, release, plan };
}

test("stable, betas, a promotion, a hot-fix and the next cycle keep their numbers and notes apart", () => {
  const { folder, git, commit, release, plan } = repository();
  const headings = () => readFileSync(join(folder, "CHANGELOG.md"), "utf8").replaceAll("\r", "").split("\n").filter((line) => line.startsWith("## ")).map((line) => line.slice(3).replace(/\d{4}-\d{2}-\d{2}/, "date"));

  // The stable that starts the channels: a release branch at main's head, then a hot-fix from it.
  commit("fix: Before channels (#2)");
  git("branch", "release/0.1");
  const first = release("--channel", "stable", "--hotfix", "release/0.1");
  assert.deepEqual([first.version, first.since, first.notes], ["0.1.25", "v0.1.24", "### Fixes\n\n- Before channels (#2)\n"]);

  commit("feat: A timeline (#3)");
  const beta0 = release("--channel", "beta");
  assert.deepEqual([beta0.version, beta0.since, beta0.notes], ["0.2.0", "v0.1.24", "### New\n\n- A timeline (#3)\n\n### Fixes\n\n- Before channels (#2)\n"]);
  commit("fix: The timeline scrolls (#4)");
  commit("feat: A timeline (#3)");
  assert.equal(release("--channel", "beta").version, "0.2.1");
  commit("fix: A bad idea (#5)");
  assert.equal(release("--channel", "beta").version, "0.2.2");

  // 0.2.2 turned out bad, so 0.2.1 is promoted: its notes join the previews it contains only.
  const stable = release("--channel", "stable", "--promote", "0.2.1");
  assert.deepEqual([stable.version, stable.branch, stable.ref], ["0.2.3", "release/0.2", "v0.2.1"]);
  assert.equal(stable.notes, "### New\n\n- A timeline (#3)\n\n### Fixes\n\n- The timeline scrolls (#4)\n- Before channels (#2)\n");
  assert.match(git("show", "v0.2.3:CHANGELOG.md"), /## 0\.2\.3 \(\d{4}-\d{2}-\d{2}\)\n\nThe 0\.2 previews, now stable\.\n\n## 0\.2\.1 /);
  assert.doesNotMatch(git("show", "v0.2.3:CHANGELOG.md"), /0\.2\.2/);

  // A fix lands on main, is cherry-picked to the release branch and released from there.
  commit("fix: Urgent (#6)");
  git("switch", "-q", "release/0.2");
  commit("fix: Urgent (#6)");
  git("switch", "-q", "main");
  const hotfix = release("--channel", "stable", "--hotfix", "release/0.2");
  assert.deepEqual([hotfix.version, hotfix.since, hotfix.notes], ["0.2.4", "v0.2.3", "### Fixes\n\n- Urgent (#6)\n"]);
  assert.throws(() => plan("--channel", "stable", "--hotfix", "release/0.1"), /Only the current stable line/);

  // The next cycle starts after the promoted beta, so the skipped 0.2.2 is listed again.
  const next = release("--channel", "beta");
  assert.deepEqual([next.version, next.since], ["0.3.0", "v0.2.1"]);
  assert.equal(next.notes, "### Fixes\n\n- Urgent (#6)\n- A bad idea (#5)\n");

  assert.deepEqual(headings(), ["0.3.0 (date, preview)", "0.2.4 (date)", "0.2.3 (date)", "0.2.2 (date, preview)", "0.2.1 (date, preview)", "0.2.0 (date, preview)", "0.1.25 (date)", "0.1.24 (date)"]);
});
