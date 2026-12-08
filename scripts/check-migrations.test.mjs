import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { listedMigrations, problems, supportedSchemas } from "./check-migrations.mjs";

const commit = (files, schemas = ["1", "2"]) => ({ files, listed: Object.keys(files).sort(), schemas });
const two = { "001-a.sql": "a1", "002-b.sql": "b1" };
const three = { ...two, "003-c.sql": "c1" };

test("the code's list is read in order, without the repeats in tests", () => {
  const source = 'include_str!("../migrations/001-a.sql"),\ninclude_str!("../migrations/002-b.sql"),\nold.execute_batch(include_str!("../migrations/001-a.sql"))';
  assert.deepEqual(listedMigrations(source), ["001-a.sql", "002-b.sql"]);
  assert.deepEqual(supportedSchemas("pub const SUPPORTED_PLUGIN_MANIFEST_SCHEMAS: [u32; 3] = [\n    1, 2, 3,\n];"), ["1", "2", "3"]);
});

test("a list that differs from the files is reported", () => {
  assert.deepEqual(problems({ head: commit(three) }), []);
  assert.equal(problems({ head: { ...commit(three), listed: ["001-a.sql", "002-b.sql"] } }).length, 1);
  assert.equal(problems({ head: { ...commit(three), listed: ["002-b.sql", "001-a.sql", "003-c.sql"] } }).length, 1);
});

test("a released migration can't change or disappear, and new ones can follow it", () => {
  assert.deepEqual(problems({ head: commit(three), released: commit(two), releasedIsAncestor: true }), []);
  assert.match(problems({ head: commit({ ...three, "002-b.sql": "b2" }), released: commit(two), releasedIsAncestor: true })[0], /002-b\.sql shipped in a release and can't change/);
  assert.match(problems({ head: commit({ "001-a.sql": "a1" }), released: commit(two), releasedIsAncestor: true })[0], /can't be removed/);
  // A release branch is older than the newest beta, so it lacks that beta's later migrations.
  assert.deepEqual(problems({ head: commit(two), released: commit(three), releasedIsAncestor: false }), []);
});

test("a release branch holds exactly the first migrations and schemas of main", () => {
  assert.deepEqual(problems({ head: commit(two), main: commit(three, ["1", "2", "3"]) }), []);
  assert.match(problems({ head: commit({ ...two, "003-hotfix.sql": "h1" }), main: commit(three) })[0], /003-hotfix\.sql is not migration 3 of main/);
  assert.match(problems({ head: commit({ ...two, "002-b.sql": "b2" }), main: commit(three) })[0], /002-b\.sql differs from main's/);
  assert.match(problems({ head: commit(two, ["1", "2", "9"]), main: commit(three, ["1", "2", "3"]) })[0], /schema list is not the start of main's/);
});

test("this repository passes against itself", () => {
  execFileSync("node", [fileURLToPath(new URL("./check-migrations.mjs", import.meta.url)), "--released", "HEAD", "--prefix-of", "HEAD"], {
    cwd: fileURLToPath(new URL("..", import.meta.url)),
  });
});
