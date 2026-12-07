import assert from "node:assert/strict";
import { test } from "node:test";

import { lockFrom, resolveLock } from "./plugins-lock.mjs";

const release = (version, sha256) => ({ version, manifestSchemaVersion: 19, packageUrl: `https://example.com/v${version}.zip`, sha256 });
const catalog = {
  schemaVersion: 1,
  plugins: [
    { id: "codex", default: true, repository: "https://github.com/example/codex", releases: [release("0.1.3", "a"), release("0.1.4", "b")] },
    { id: "blender", repository: "https://github.com/example/blender", releases: [release("1.0.0", "c")] },
    { id: "canvas", default: true, repository: "https://github.com/example/canvas", releases: [release("0.1.0", "d")] },
  ],
};

test("the lock takes the newest release of each default plugin, in a stable order", () => {
  assert.deepEqual(lockFrom(catalog), { plugins: { canvas: { version: "0.1.0", sha256: "d" }, codex: { version: "0.1.4", sha256: "b" } } });
  assert.deepEqual(Object.keys(lockFrom(catalog).plugins), ["canvas", "codex"]);
  assert.throws(() => lockFrom({ plugins: [{ id: "new", default: true, releases: [] }] }), /no registry release/);
});

test("a release branch keeps its locked versions while the registry moves on", () => {
  const lock = { plugins: { codex: { version: "0.1.3", sha256: "a" } } };
  assert.deepEqual(resolveLock(lock, catalog), [
    { id: "codex", version: "0.1.3", repository: "https://github.com/example/codex", packageUrl: "https://example.com/v0.1.3.zip" },
  ]);
});

test("a lock the registry doesn't back is refused", () => {
  assert.throws(() => resolveLock({ plugins: { codex: { version: "0.1.3", sha256: "x" } } }, catalog), /another digest/);
  assert.throws(() => resolveLock({ plugins: { codex: { version: "9.9.9", sha256: "a" } } }, catalog), /not in the registry/);
  assert.throws(() => resolveLock({ plugins: { blender: { version: "1.0.0", sha256: "c" } } }, catalog), /not a default plugin/);
});
