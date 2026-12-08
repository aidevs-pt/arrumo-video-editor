#!/usr/bin/env node
// `tauri build` refuses to package the app when one of Tauri's npm packages and its crate are on
// different major or minor versions. Only a release runs `tauri build`; the checks on a pull
// request compile with Cargo alone, so an update that moves one side would pass them and stop the
// next release. This compares the two lock files the same way.
//
//   node scripts/check-tauri-versions.mjs   fails when a pair differs
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** The crate an npm package of Tauri pairs with: the API with `tauri`, a plugin with its own crate. */
function crateOf(name) {
  if (name === "@tauri-apps/api") return "tauri";
  return name.startsWith("@tauri-apps/plugin-") ? `tauri-${name.slice("@tauri-apps/".length)}` : null;
}

/** Tauri's npm packages the app depends on, with the version pnpm locked. */
export function npmVersions(pnpmLock) {
  const entry = /^ {6}'?(@tauri-apps\/[^':]+)'?:\r?\n {8}specifier: .*\r?\n {8}version: ([^\s(]+)/gm;
  return new Map([...pnpmLock.matchAll(entry)].map((match) => [match[1], match[2]]));
}

/** The `tauri` crate and every Tauri plugin crate, with the version Cargo locked. */
export function crateVersions(cargoLock) {
  const entry = /^name = "(tauri(?:-plugin-[a-z0-9-]+)?)"\r?\nversion = "([^"]+)"/gm;
  return new Map([...cargoLock.matchAll(entry)].map((match) => [match[1], match[2]]));
}

/** Every npm package whose crate is on another major or minor version. */
export function mismatches(pnpmLock, cargoLock) {
  const crates = crateVersions(cargoLock);
  const release = (version) => version.split(".").slice(0, 2).join(".");
  return [...npmVersions(pnpmLock)]
    .map(([npm, npmVersion]) => ({ npm, npmVersion, crate: crateOf(npm) }))
    .filter(({ crate }) => crates.has(crate))
    .map((pair) => ({ ...pair, crateVersion: crates.get(pair.crate) }))
    .filter(({ npmVersion, crateVersion }) => release(npmVersion) !== release(crateVersion));
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const found = mismatches(readFileSync("pnpm-lock.yaml", "utf8"), readFileSync("Cargo.lock", "utf8"));
  if (found.length) {
    const lines = found.map(({ npm, npmVersion, crate, crateVersion }) => `  ${npm} ${npmVersion}, ${crate} ${crateVersion}`);
    console.error(
      `Tauri's npm packages and crates must be on the same major and minor version, or \`tauri build\` refuses to package the app:\n${lines.join("\n")}\nMove both sides in the same pull request.`,
    );
    process.exit(1);
  }
}
