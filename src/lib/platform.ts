/** The desktop platform marked on <html> by the appearance script, or "" in a browser that is none
 * of them. */
export function platform(): "mac" | "windows" | "linux" | "" {
  if (typeof document === "undefined") return "";
  const value = document.documentElement.dataset.platform;
  return value === "mac" || value === "windows" || value === "linux" ? value : "";
}

/** Linux web views composite in software: every animated canvas frame repaints the page. */
export const softwareCompositing = () => platform() === "linux";
