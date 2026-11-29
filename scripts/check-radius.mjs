// Fails the build when a component uses a corner radius outside the scale in DESIGN.md.
// Radii come from the named steps (rounded-xs … rounded-2xl, rounded-thumb, rounded-dialog);
// arbitrary values and the unused 3xl/4xl steps are how the scale drifted before.
import fs from "node:fs";
import path from "node:path";

const banned = /\brounded(?:-[tblrse]{1,2})?-(?:\[(?!inherit\])[^\]]+\]|3xl|4xl)/g;
const problems = [];
function walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(file);
    else if (/\.(tsx|ts|css)$/.test(entry.name)) {
      fs.readFileSync(file, "utf8").split("\n").forEach((line, index) => {
        for (const match of line.matchAll(banned)) problems.push(`${file}:${index + 1}: ${match[0]}`);
      });
    }
  }
}
walk("src");
if (problems.length) {
  console.error(`Corner radii outside the scale (see DESIGN.md):\n${problems.join("\n")}`);
  process.exit(1);
}
