"use client";

import { ShaderCanvas } from "@/components/glass/shader-canvas";
import { type ReactNode, useEffect, useState } from "react";
import { cn } from "@/lib/utils";

/** Seconds until every tile is in place. */
const SETTLED = 2.4;

// The welcome azulejo: one 84px tile with corner rings, four pills, edge diamonds and a yellow
// centre. Each tile starts scattered, turned and faded, then flies into its cell; the quarter rings
// of neighbouring tiles close into full rings as they land.
const ASSEMBLY = `#version 300 es
precision highp float;
uniform vec2 u_resolution;
uniform float u_ratio;
uniform float u_time;
uniform vec3 u_accent;
out vec4 color;

const float T = 84.0;

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float ring(vec2 p, vec2 c, float r, float w) { return abs(length(p - c) - r) - w * 0.5; }
float pill(vec2 p, vec2 c, vec2 h) {
  float r = min(h.x, h.y);
  vec2 d = abs(p - c) - h + r;
  return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - r;
}
float diamond(vec2 p, vec2 c, float s) { vec2 d = abs(p - c); return (d.x + d.y - s) * 0.7071; }
float fill(float d, float aa) { return 1.0 - smoothstep(-aa, aa, d); }

// White coverage and accent coverage of one tile, in its own 0..84 coordinates.
vec2 tile(vec2 q, float aa) {
  if (q.x < 0.0 || q.y < 0.0 || q.x > T || q.y > T) return vec2(0.0);
  float a = 0.0;
  for (int i = 0; i < 4; i++) {
    vec2 c = vec2(float(i % 2), float(i / 2)) * T;
    a = max(a, 0.23 * fill(ring(q, c, 24.0, 5.0), aa));
    a = max(a, 0.16 * fill(ring(q, c, 13.0, 2.0), aa));
  }
  a = max(a, 0.23 * fill(pill(q, vec2(42.0, 27.5), vec2(4.0, 7.5)), aa));
  a = max(a, 0.23 * fill(pill(q, vec2(42.0, 56.5), vec2(4.0, 7.5)), aa));
  a = max(a, 0.23 * fill(pill(q, vec2(27.5, 42.0), vec2(7.5, 4.0)), aa));
  a = max(a, 0.23 * fill(pill(q, vec2(56.5, 42.0), vec2(7.5, 4.0)), aa));
  a = max(a, 0.16 * fill(diamond(q, vec2(42.0, 0.0), 5.0), aa));
  a = max(a, 0.16 * fill(diamond(q, vec2(42.0, T), 5.0), aa));
  a = max(a, 0.16 * fill(diamond(q, vec2(0.0, 42.0), 5.0), aa));
  a = max(a, 0.16 * fill(diamond(q, vec2(T, 42.0), 5.0), aa));
  return vec2(a, fill(length(q - 42.0) - 4.5, aa));
}

void main() {
  vec2 px = vec2(gl_FragCoord.x, u_resolution.y - gl_FragCoord.y) / u_ratio;
  vec2 cell = floor(px / T);
  float aa = 0.6 / u_ratio + 0.2;
  vec2 cover = vec2(0.0);
  for (int j = -2; j <= 2; j++) {
    for (int i = -2; i <= 2; i++) {
      vec2 c = cell + vec2(float(i), float(j));
      vec2 h = vec2(hash(c), hash(c + 19.19));
      float delay = 0.1 + h.x * 0.6 + c.y * 0.06;
      float p = clamp((u_time - delay) / 0.95, 0.0, 1.0);
      float e = 1.0 - pow(1.0 - p, 3.0);
      float away = 1.0 - e;
      vec2 offset = away * ((h * 2.0 - 1.0) * vec2(1.5, 1.1) * T + vec2(0.0, 0.55 * T));
      float angle = away * (h.y - 0.5) * 2.2;
      float scale = mix(0.62, 1.0, e);
      vec2 q = px - c * T - offset - 0.5 * T;
      q = mat2(cos(angle), sin(angle), -sin(angle), cos(angle)) * q / scale + 0.5 * T;
      cover = max(cover, tile(q, aa / scale) * smoothstep(0.0, 0.4, p));
    }
  }
  float alpha = cover.x * (1.0 - cover.y) + cover.y;
  color = vec4(vec3(cover.x) * (1.0 - cover.y) + u_accent * cover.y, alpha);
}`;

const ACCENT: [number, number, number] = [0.98, 0.78, 0.18];

/** The welcome panel's azulejo tiles assembling themselves, then resting. Reduced motion shows
 * them already in place. */
export function TileAssembly({ className, fallback }: { className?: string; fallback?: ReactNode }) {
  const ready = useLaunchDone();
  return (
    <div aria-hidden="true" className={cn("pointer-events-none", className)}>
      {ready && <ShaderCanvas fragment={ASSEMBLY} uniforms={{ u_accent: ACCENT }} scale={1} fps={60} still={SETTLED} until={SETTLED} fallback={fallback} />}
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
