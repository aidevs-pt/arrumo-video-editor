"use client";

import { LATTICE_GLSL, LATTICE_THEMES, LATTICE_TILE } from "@/components/glass/azulejo";
import { ShaderCanvas } from "@/components/glass/shader-canvas";
import { useAppearance } from "@/lib/appearance";

// Azulejo tiles: corner arcs that meet as quatrefoils, a ring in each tile and the tile joints,
// under a soft diagonal light.
const LATTICE = `#version 300 es
precision highp float;
uniform vec2 u_resolution;
uniform float u_ratio;
uniform float u_time;
uniform vec3 u_top;
uniform vec3 u_bottom;
uniform vec3 u_line;
uniform float u_strength;
out vec4 color;

${LATTICE_GLSL}

void main() {
  vec2 uv = gl_FragCoord.xy / u_resolution;
  float tile = ${LATTICE_TILE.toFixed(1)} * u_ratio;
  vec2 p = gl_FragCoord.xy / tile + vec2(u_time * 0.012, u_time * 0.007);
  p += 0.05 * vec2(sin(p.y * 0.8 + u_time * 0.11), cos(p.x * 0.7 + u_time * 0.09));
  float pixel = 1.0 / tile;
  float line = 1.0 - smoothstep(pixel * 0.5, pixel * 1.6, lattice(p));
  float light = 0.5 + 0.5 * sin(dot(p, vec2(0.31, 0.19)) - u_time * 0.2);
  vec3 base = mix(u_bottom, u_top, smoothstep(0.0, 1.0, uv.y * 0.85 + uv.x * 0.15));
  color = vec4(mix(base, u_line, line * u_strength * (0.55 + 0.45 * light)), 1.0);
}`;

/** The window behind the floating shell: cobalt with an azulejo lattice. The gradient under
 * the canvas is the whole backdrop where WebGL2 is missing. */
export function GlassBackdrop() {
  const { dark } = useAppearance();
  return (
    <div aria-hidden="true" className="glass-backdrop pointer-events-none fixed inset-0 -z-10 max-md:hidden">
      {/* One still frame, redrawn on resize and theme change: animating the whole window cost about
          60% of a core in the Linux web view for a drift nobody watches. */}
      <ShaderCanvas key={dark ? "dark" : "light"} fragment={LATTICE} uniforms={LATTICE_THEMES[dark ? "dark" : "light"]} scale={0.5} still={0} until={0} />
    </div>
  );
}
