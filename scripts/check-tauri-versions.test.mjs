import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { crateVersions, mismatches, npmVersions } from "./check-tauri-versions.mjs";

const pnpmLock = (versions) =>
  [
    "lockfileVersion: '9.0'",
    "",
    "importers:",
    "",
    "  .:",
    "    dependencies:",
    ...Object.entries(versions).flatMap(([name, version]) => [`      '${name}':`, `        specifier: ^${version}`, `        version: ${version}`]),
    "      react:",
    "        specifier: 19.3.1",
    "        version: 19.3.1",
    "",
    "packages:",
    "",
    "  '@tauri-apps/api@9.9.9':",
    "    resolution: {integrity: sha512-x}",
    "",
  ].join("\n");

const cargoLock = (versions) =>
  ["version = 4", "", ...Object.entries(versions).flatMap(([name, version]) => ["[[package]]", `name = "${name}"`, `version = "${version}"`, ""])].join("\n");

test("the same minor version on both sides passes, whatever the patch", () => {
  const npm = pnpmLock({ "@tauri-apps/api": "2.12.5", "@tauri-apps/plugin-dialog": "2.8.4" });
  const cargo = cargoLock({ tauri: "2.12.7", "tauri-plugin-dialog": "2.8.0", "tauri-build": "2.7.6", "tauri-utils": "2.10.4" });
  assert.deepEqual(mismatches(npm, cargo), []);
});

test("an npm package ahead of its crate is named, and so is a crate ahead of its package", () => {
  const cargo = cargoLock({ tauri: "2.12.7", "tauri-plugin-dialog": "2.8.4" });
  assert.deepEqual(mismatches(pnpmLock({ "@tauri-apps/api": "2.13.0", "@tauri-apps/plugin-dialog": "2.9.0" }), cargo), [
    { npm: "@tauri-apps/api", npmVersion: "2.13.0", crate: "tauri", crateVersion: "2.12.7" },
    { npm: "@tauri-apps/plugin-dialog", npmVersion: "2.9.0", crate: "tauri-plugin-dialog", crateVersion: "2.8.4" },
  ]);
  assert.deepEqual(
    mismatches(pnpmLock({ "@tauri-apps/api": "2.12.5" }), cargoLock({ tauri: "3.0.0" })).map(({ npm }) => npm),
    ["@tauri-apps/api"],
  );
});

test("only pairs are compared: the command line tool and a side without a partner are left alone", () => {
  const npm = pnpmLock({ "@tauri-apps/cli": "2.13.0", "@tauri-apps/plugin-notification": "2.8.1" });
  assert.deepEqual(mismatches(npm, cargoLock({ tauri: "2.12.7", "tauri-plugin-updater": "2.14.1" })), []);
});

test("lock files checked out with Windows line endings read the same", () => {
  const npm = pnpmLock({ "@tauri-apps/api": "2.13.0" }).replaceAll("\n", "\r\n");
  const cargo = cargoLock({ tauri: "2.12.7" }).replaceAll("\n", "\r\n");
  assert.deepEqual(Object.fromEntries(npmVersions(npm)), { "@tauri-apps/api": "2.13.0" });
  assert.deepEqual(Object.fromEntries(crateVersions(cargo)), { tauri: "2.12.7" });
  assert.equal(mismatches(npm, cargo).length, 1);
});

test("the app's own lock files are read and agree", () => {
  const npm = readFileSync(new URL("../pnpm-lock.yaml", import.meta.url), "utf8");
  const cargo = readFileSync(new URL("../Cargo.lock", import.meta.url), "utf8");
  assert.ok(npmVersions(npm).has("@tauri-apps/api"), "the API package was not found in pnpm-lock.yaml");
  assert.ok(crateVersions(cargo).has("tauri"), "the tauri crate was not found in Cargo.lock");
  assert.deepEqual(mismatches(npm, cargo), []);
});
