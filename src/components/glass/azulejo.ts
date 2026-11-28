import type { ShaderUniforms } from "@/components/glass/shader-canvas";

/** The azulejo tile both the window and the welcome panel draw: corner arcs that meet as
 * quatrefoils, a ring in each tile and the tile joints. Distance to the nearest line, in tile
 * units, for a point in tile space. */
export const LATTICE_GLSL = `
float lattice(vec2 p) {
  vec2 f = fract(p) - 0.5;
  vec2 c = abs(f);
  float arcs = abs(length(c - 0.5) - 0.5);
  float ring = abs(length(f) - 0.2);
  float joint = abs(max(c.x, c.y) - 0.5);
  return min(min(arcs, ring), joint);
}`;

/** Tile size in CSS pixels. */
export const LATTICE_TILE = 132;

export const LATTICE_THEMES: Record<"light" | "dark", ShaderUniforms> = {
  light: { u_top: [0.161, 0.255, 0.769], u_bottom: [0.098, 0.153, 0.537], u_line: [0.96, 0.97, 1], u_strength: 0.16 },
  dark: { u_top: [0.071, 0.106, 0.290], u_bottom: [0.035, 0.051, 0.157], u_line: [0.55, 0.62, 1], u_strength: 0.14 },
};
