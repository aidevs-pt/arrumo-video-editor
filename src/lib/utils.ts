export { cn } from "cn"

/** Markdown reduced to plain prose for one- or two-line previews: headings dropped, link text kept,
 * list and emphasis marks removed, lines joined. */
export function markdownPreview(markdown: string) {
  return markdown.split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => line
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/^(?:[-*+]|\d+[.)])\s+/, "")
      .replace(/^>\s?/, "")
      .replace(/[*_`~]/g, ""))
    .join(" ");
}
