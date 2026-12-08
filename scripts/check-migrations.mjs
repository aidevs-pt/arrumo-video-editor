#!/usr/bin/env node
// Database migrations are numbered in one line, and a database only records how many it has run.
// So a migration must mean the same thing in every copy of Arrumo that ever ran it:
//
//   - A migration that shipped in a release, beta or stable, is frozen. People have already run
//     it; a mistake is corrected by a new migration, never by editing one.
//   - A release branch holds exactly the first migrations of main. A hot-fix that added its own
//     would give one number two meanings and corrupt data on the next upgrade, so a fix that
//     needs a schema change waits for the next stable release. The same goes for the list of
//     plugin manifest schemas.
//
//   node scripts/check-migrations.mjs [--released <tag>] [--prefix-of <ref>]
//
// Always checks that the list in the code matches the files. `--released` compares with the
// newest release; `--prefix-of` is for release branches and names main.
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const FOLDER = "crates/workspaces/migrations";
const LIST = "crates/workspaces/src/lib.rs";
const SCHEMAS = "crates/workspaces/src/plugin_catalog.rs";

/** The migrations the code runs, in order, without the repeats in its tests. */
export function listedMigrations(source) {
  return [...new Set([...source.matchAll(/include_str!\("\.\.\/migrations\/([^"]+\.sql)"\)/g)].map((match) => match[1]))];
}

/** The plugin manifest schema versions the code supports. */
export function supportedSchemas(source) {
  const list = /SUPPORTED_PLUGIN_MANIFEST_SCHEMAS: \[u32; \d+\] = \[([^\]]*)\]/.exec(source)?.[1] ?? "";
  return list.split(",").map((value) => value.trim()).filter(Boolean);
}

/**
 * The problems found. `head`, `released` and `main` each describe a commit: `files` maps a
 * migration's name to its content's id, `listed` is the code's list, `schemas` the schema list.
 * `releasedIsAncestor` says the release is part of this commit's history.
 */
export function problems({ head, released, releasedIsAncestor, main }) {
  const found = [];
  const names = Object.keys(head.files).sort();
  if (JSON.stringify(head.listed) !== JSON.stringify(names)) {
    found.push(`The migration list in ${LIST} and the files in ${FOLDER} differ, or are not in number order.`);
  }
  if (released) {
    for (const [name, id] of Object.entries(released.files)) {
      if (head.files[name] === undefined) {
        if (releasedIsAncestor) found.push(`${name} shipped in a release and can't be removed.`);
      } else if (head.files[name] !== id) {
        found.push(`${name} shipped in a release and can't change. Correct it with a new migration.`);
      }
    }
  }
  if (main) {
    const mainNames = Object.keys(main.files).sort();
    names.forEach((name, index) => {
      if (mainNames[index] !== name) found.push(`${name} is not migration ${index + 1} of main. A release branch can't add a migration of its own.`);
      else if (main.files[name] !== head.files[name]) found.push(`${name} differs from main's.`);
    });
    if (head.schemas.some((schema, index) => main.schemas[index] !== schema)) {
      found.push("The plugin manifest schema list is not the start of main's. A release branch can't add a schema of its own.");
    }
  }
  return found;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const args = process.argv.slice(2);
  const option = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  const git = (...command) => execFileSync("git", command, { encoding: "utf8" }).trim();
  const show = (ref, path) => git("show", `${ref}:${path}`);
  const at = (ref) => ({
    files: Object.fromEntries(
      git("ls-tree", ref, `${FOLDER}/`)
        .split("\n")
        .filter(Boolean)
        .map((line) => {
          const [, , id, path] = line.split(/\s+/);
          return [path.slice(FOLDER.length + 1), id];
        }),
    ),
    listed: listedMigrations(show(ref, LIST)),
    schemas: supportedSchemas(show(ref, SCHEMAS)),
  });
  const released = option("--released");
  const main = option("--prefix-of");
  const ancestor = (ref) => {
    try {
      git("merge-base", "--is-ancestor", ref, "HEAD");
      return true;
    } catch {
      return false;
    }
  };
  const found = problems({
    head: at("HEAD"),
    released: released && at(released),
    releasedIsAncestor: Boolean(released) && ancestor(released),
    main: main && at(main),
  });
  for (const problem of found) console.error(problem);
  process.exit(found.length ? 1 : 0);
}
