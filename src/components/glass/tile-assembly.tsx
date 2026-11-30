"use client";

import { LATTICE_GLSL, LATTICE_THEMES, LATTICE_TILE } from "@/components/glass/azulejo";
import { ShaderCanvas } from "@/components/glass/shader-canvas";
import { useAppearance } from "@/lib/appearance";
import { type ReactNode, useEffect, useState } from "react";
import { cn } from "@/lib/utils";

/** Seconds until every tile is in place. */
const SETTLED = 2.4;

// The window's azulejo tile, assembling: each tile starts scattered, turned and faded, then flies
// into its cell; the corner arcs of neighbouring tiles close into quatrefoils as they land. At rest
// it matches the lattice behind the workspace window.
const ASSEMBLY = `#version 300 es
precision highp float;
uniform vec2 u_resolution;
uniform float u_ratio;
uniform float u_time;
uniform vec3 u_line;
uniform float u_strength;
out vec4 color;
${LATTICE_GLSL}

const float T = ${LATTICE_TILE.toFixed(1)};

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }

void main() {
  vec2 px = vec2(gl_FragCoord.x, u_resolution.y - gl_FragCoord.y) / u_ratio;
  vec2 cell = floor(px / T);
  float cover = 0.0;
  for (int j = -2; j <= 2; j++) {
    for (int i = -2; i <= 2; i++) {
      vec2 c = cell + vec2(float(i), float(j));
      vec2 h = vec2(hash(c), hash(c + 19.19));
      float delay = 0.1 + h.x * 0.6 + c.y * 0.08;
      float p = clamp((u_time - delay) / 0.95, 0.0, 1.0);
      float e = 1.0 - pow(1.0 - p, 3.0);
      float away = 1.0 - e;
      vec2 offset = away * ((h * 2.0 - 1.0) * vec2(1.5, 1.1) * T + vec2(0.0, 0.55 * T));
      float angle = away * (h.y - 0.5) * 2.2;
      float scale = mix(0.62, 1.0, e);
      vec2 q = px - c * T - offset - 0.5 * T;
      q = (mat2(cos(angle), sin(angle), -sin(angle), cos(angle)) * q / scale + 0.5 * T) / T;
      if (q.x < 0.0 || q.y < 0.0 || q.x > 1.0 || q.y > 1.0) continue;
      float pixel = 1.0 / (T * scale);
      float line = 1.0 - smoothstep(pixel * 0.5, pixel * 1.6, lattice(q));
      cover = max(cover, line * smoothstep(0.0, 0.4, p));
    }
  }
  // The window's soft diagonal light, still.
  float light = 0.5 + 0.5 * sin(dot(px / T * vec2(1.0, -1.0), vec2(0.31, 0.19)));
  float alpha = cover * u_strength * (0.55 + 0.45 * light);
  color = vec4(u_line * alpha, alpha);
}`;

/** The welcome panel's azulejo tiles assembling themselves, then resting as the window's lattice. Reduced motion shows
 * them already in place. */
export function TileAssembly({ className, fallback }: { className?: string; fallback?: ReactNode }) {
  const ready = useLaunchDone();
  const theme = useAppearance().dark ? "dark" : "light";
  return (
    <div aria-hidden="true" className={cn("pointer-events-none", className)}>
      {ready && <ShaderCanvas fragment={ASSEMBLY} uniforms={{ u_line: LATTICE_THEMES[theme].u_line, u_strength: LATTICE_THEMES[theme].u_strength }} scale={1} fps={60} still={SETTLED} until={SETTLED} fallback={fallback} />}
    </div>
  );
}

/** True once the launch face has gone, so the tiles assemble where the person can see them. */
function useLaunchDone() {
  const [done, setDone] = useState(false);
  useEffect(() => {
    const root = document.documentElement;
    const check = () => {
      if (root.hasAttribute("data-app-ready") || root.hasAttribute("data-no-splash")) setDone(true);
    };
    check();
    const observer = new MutationObserver(check);
    observer.observe(root, { attributes: true, attributeFilter: ["data-app-ready", "data-no-splash"] });
    return () => observer.disconnect();
  }, []);
  return done;
}
