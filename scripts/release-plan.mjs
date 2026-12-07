#!/usr/bin/env node
// Decides what a release run makes: its version, the commit it is cut from and the branch its
// version commit goes to. The minor number is the cycle:
//
//   beta     cut from main. The next patch of the cycle, or the next minor's `.0` once the cycle
//            has a stable release: 0.2.0, 0.2.1, ... then 0.3.0
//   promote  a stable release cut from a beta's tag onto a new `release/X.Y` branch. It takes the
//            next free patch of the cycle: betas up to 0.2.2 give stable 0.2.3
//   hotfix   a stable release from the newest `release/X.Y` branch: 0.2.4
//
//   node scripts/release-plan.mjs --channel beta [--version major|X.Y.Z]
//   node scripts/release-plan.mjs --channel stable --promote 0.2.2 [--version X.Y.Z]
//   node scripts/release-plan.mjs --channel stable --hotfix release/0.2 [--version X.Y.Z]
//
// Run it in a full clone. Prints JSON: version, kind, ref, branch, createBranch and since (the tag
// the release's notes start after). Betas are the versions main's CHANGELOG.md marks as preview.
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { compareVersions, parseVersion } from "./changelog.mjs";
import { parseChangelog } from "./update-history.mjs";

const VERSION = /^\d+\.\d+\.\d+$/;
const cycleOf = (version) => parseVersion(version).slice(0, 2).join(".");
const highest = (versions) => [...versions].sort(compareVersions).at(-1);

/**
 * `facts` describes the repository: `tags` (every released version), `onMain` (those main
 * contains), `previews` (those main's changelog marks as preview) and `branches` (the cycles that
 * have a `release/X.Y` branch).
 */
export function planRelease({ channel, promote, hotfix, version: asked }, facts) {
  const { tags, onMain, previews, branches } = facts;
  const inCycle = (cycle) => tags.filter((tag) => cycleOf(tag) === cycle);
  const nextPatch = (cycle) => {
    const released = inCycle(cycle);
    return `${cycle}.${released.length ? parseVersion(highest(released))[2] + 1 : 0}`;
  };
  const stableCycles = [...new Set([...branches, ...tags.filter((tag) => !previews.includes(tag)).map(cycleOf)])];
  const newestStableCycle = highest(stableCycles.map((cycle) => `${cycle}.0`));
  const fail = (message) => {
    throw new Error(message);
  };
  const exact = asked && asked !== "major" ? asked : undefined;
  if (exact && !VERSION.test(exact)) fail(`"${exact}" is not a version such as 0.2.0.`);

  let plan;
  if (channel === "beta") {
    if (promote || hotfix) fail("A beta is cut from main; promote and hotfix are for stable releases.");
    const latest = highest(onMain) ?? fail("main has no release yet.");
    const [major, minor] = parseVersion(latest);
    const cycle = cycleOf(latest);
    // The cycle is over once it has a stable release: its newest version isn't a preview, or one
    // of its versions lives on a release branch.
    const finished = !previews.includes(latest) || branches.includes(cycle) || inCycle(cycle).some((tag) => !onMain.includes(tag));
    const computed = asked === "major" ? `${major + 1}.0.0` : finished ? `${major}.${minor + 1}.0` : nextPatch(cycle);
    const version = exact ?? computed;
    if (compareVersions(version, highest(tags)) <= 0) fail(`${version} is not higher than ${highest(tags)}, the newest release.`);
    plan = { version, kind: "beta", ref: "main", branch: "main", createBranch: false, newCycle: finished || cycleOf(version) !== cycle };
  } else if (channel === "stable" && promote) {
    if (hotfix) fail("Give promote or hotfix, not both.");
    if (asked === "major") fail("A stable release keeps the version line of the beta it is made from.");
    if (!onMain.includes(promote) || !previews.includes(promote)) fail(`${promote} is not a beta released from main.`);
    const cycle = cycleOf(promote);
    if (branches.includes(cycle)) fail(`release/${cycle} exists, so the ${cycle} cycle already has a stable release. Use hotfix.`);
    if (newestStableCycle && compareVersions(`${cycle}.0`, newestStableCycle) <= 0) fail(`${cycle} is not newer than the current stable line, ${cycleOf(newestStableCycle)}.`);
    plan = { version: exact ?? nextPatch(cycle), kind: "promote", ref: `v${promote}`, branch: `release/${cycle}`, createBranch: true };
  } else if (channel === "stable" && hotfix) {
    if (asked === "major") fail("A hot-fix keeps its version line.");
    const cycle = /^release\/(\d+\.\d+)$/.exec(hotfix)?.[1] ?? fail(`"${hotfix}" is not a release branch such as release/0.2.`);
    if (!branches.includes(cycle)) fail(`${hotfix} does not exist.`);
    if (compareVersions(`${cycle}.0`, newestStableCycle) < 0) fail(`Only the current stable line, release/${cycleOf(newestStableCycle)}, gets hot-fixes.`);
    plan = { version: exact ?? nextPatch(cycle), kind: "hotfix", ref: hotfix, branch: hotfix, createBranch: false };
  } else {
    fail("Give --channel beta, or --channel stable with --promote <beta version> or --hotfix <release/X.Y>.");
  }
  if (plan.kind !== "beta") {
    const cycle = plan.branch.slice("release/".length);
    if (cycleOf(plan.version) !== cycle) fail(`${plan.version} is outside the ${cycle} line.`);
    const newest = highest(inCycle(cycle));
    if (newest && compareVersions(plan.version, newest) <= 0) fail(`${plan.version} is not higher than ${newest}, the newest ${cycle} release.`);
  }
  return plan;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const args = process.argv.slice(2);
  const option = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] || undefined : undefined);
  const git = (...command) => execFileSync("git", command, { encoding: "utf8" }).trim();
  const lines = (...command) => git(...command).split("\n").filter(Boolean);
  const main = option("--main") ?? "origin/main";
  const versions = (found) => found.filter((tag) => /^v\d+\.\d+\.\d+$/.test(tag)).map((tag) => tag.slice(1));
  const prefix = main.includes("/") ? `${main.split("/")[0]}/` : "";
  const facts = {
    tags: versions(lines("tag", "--list", "v*")),
    onMain: versions(lines("tag", "--list", "v*", "--merged", main)),
    previews: parseChangelog(git("show", `${main}:CHANGELOG.md`)).filter((entry) => entry.preview).map((entry) => entry.version),
    branches: lines("for-each-ref", "--format=%(refname:short)", prefix ? `refs/remotes/${prefix}release/*` : "refs/heads/release/*")
      .map((branch) => /release\/(\d+\.\d+)$/.exec(branch)?.[1])
      .filter(Boolean),
  };
  try {
    const { newCycle, ...plan } = planRelease(
      { channel: option("--channel"), promote: option("--promote"), hotfix: option("--hotfix"), version: option("--version") },
      facts,
    );
    const ref = plan.ref.startsWith("v") ? plan.ref : `${prefix}${plan.ref}`;
    // A cycle's first beta lists everything since the beta the last stable was made from, so a
    // beta that was skipped at promotion still reaches stable users' notes later.
    const stables = facts.tags.filter((tag) => !facts.onMain.includes(tag));
    const from = newCycle && stables.length ? git("merge-base", ref, `v${highest(stables)}`) : ref;
    const since = highest(versions(lines("tag", "--list", "v*", "--merged", from)));
    process.stdout.write(`${JSON.stringify({ ...plan, since: since ? `v${since}` : null })}\n`);
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
