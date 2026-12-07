#!/usr/bin/env node
// plugins.lock.json names the release of each default plugin that this branch bundles, so a
// release build is the same whenever it runs: main moves the lock forward by pull request, and a
// release branch keeps the versions it was tested with. The packages still come from the plugin
// registry and are checked against its digests; no plugin file is stored here.
//
//   node scripts/plugins-lock.mjs update <catalog.json>  locks the newest release of every default plugin
//   node scripts/plugins-lock.mjs check <catalog.json>   fails unless every locked release is in the
//                                                        registry with the same digest
//   node scripts/plugins-lock.mjs list <catalog.json>    prints id, version, repository and package
//                                                        URL of each locked plugin, tab-separated
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const LOCK = "plugins.lock.json";

/** The newest registry release of every default plugin, by id. */
export function lockFrom(catalog) {
  const plugins = {};
  for (const plugin of [...catalog.plugins].sort((left, right) => left.id.localeCompare(right.id))) {
    if (!plugin.default) continue;
    const release = plugin.releases?.at(-1);
    if (!release) throw new Error(`${plugin.id} has no registry release; publish it first.`);
    plugins[plugin.id] = { version: release.version, sha256: release.sha256 };
  }
  return { plugins };
}

/** Each locked plugin with its registry release; throws when the registry doesn't carry it as locked. */
export function resolveLock(lock, catalog) {
  return Object.entries(lock.plugins).map(([id, locked]) => {
    const plugin = catalog.plugins.find((entry) => entry.id === id);
    if (!plugin?.default) throw new Error(`${id} is locked but is not a default plugin in the registry.`);
    const release = plugin.releases?.find((entry) => entry.version === locked.version);
    if (!release) throw new Error(`${id} ${locked.version} is locked but is not in the registry.`);
    if (release.sha256 !== locked.sha256) throw new Error(`${id} ${locked.version} has another digest in the registry than in ${LOCK}.`);
    return { id, version: locked.version, repository: plugin.repository, packageUrl: release.packageUrl };
  });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const [command, catalogPath] = process.argv.slice(2);
  if (!["update", "check", "list"].includes(command) || !catalogPath) {
    console.error("Usage: node scripts/plugins-lock.mjs update|check|list <catalog.json>");
    process.exit(1);
  }
  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  try {
    if (command === "update") {
      writeFileSync(LOCK, `${JSON.stringify(lockFrom(catalog), null, 2)}\n`);
    } else {
      const locked = resolveLock(JSON.parse(readFileSync(LOCK, "utf8")), catalog);
      if (command === "list") for (const plugin of locked) console.log([plugin.id, plugin.version, plugin.repository, plugin.packageUrl].join("\t"));
    }
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
