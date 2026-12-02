// Fails the build when a script uses syntax the oldest supported web engine cannot parse.
// The macOS window runs on the system's Safari engine, and the `browserslist` floor in
// package.json (Safari 15.4) decides what the bundler lowers. One unparsable chunk stops the
// whole app from starting, so this checks the output rather than trusting the setting.
import fs from "node:fs";
import path from "node:path";
import { parse } from "acorn";

const root = "out/_next/static";
const problems = [];

function scripts(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) return scripts(file);
    return entry.name.endsWith(".js") ? [file] : [];
  });
}

function visit(node, file) {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const child of node) visit(child, file);
    return;
  }
  // Safari 16.4 added both: class static blocks and lookbehind in regular expression literals.
  if (node.type === "StaticBlock") problems.push(`${file}:${node.start}: class static block`);
  if (node.regex && /\(\?<[=!]/.test(node.regex.pattern)) problems.push(`${file}:${node.start}: lookbehind /${node.regex.pattern.slice(0, 40)}/`);
  for (const key in node) if (key !== "type") visit(node[key], file);
}

for (const file of scripts(root)) {
  try {
    visit(parse(fs.readFileSync(file, "utf8"), { ecmaVersion: 2022, sourceType: "script", allowHashBang: true }), file);
  } catch (error) {
    problems.push(`${file}: ${error.message}`);
  }
}

if (problems.length) {
  console.error(`Scripts the oldest supported web engine cannot parse (see browserslist in package.json):\n${problems.join("\n")}`);
  process.exit(1);
}
