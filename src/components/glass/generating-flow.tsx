"use client";

import { ShaderCanvas } from "@/components/glass/shader-canvas";
import { useState } from "react";
import { softwareCompositing } from "@/lib/platform";
import { cn } from "@/lib/utils";

// Light streams drifting through the cobalt like current in water, with a glint sweeping across
// them: the agent at work. Drawn over the agent colour, so it only adds light. No yellow: that is
// kept for what needs the person.
const FLOW = `#version 300 es
precision highp float;
uniform vec2 u_resolution;
uniform float u_time;
uniform float u_working;
uniform float u_ratio;
uniform float u_frost;
out vec4 color;

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  vec2 u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), u.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), u.x), u.y);
}
float fbm(vec2 p) {
  float v = 0.0, a = 0.5;
  for (int i = 0; i < 4; i++) { v += a * noise(p); p = p * 2.03 + 7.1; a *= 0.5; }
  return v;
}

void main() {
  vec2 uv = gl_FragCoord.xy / u_resolution;
  vec2 p = gl_FragCoord.xy / u_resolution.y * 2.4;
  float t = u_time * 0.07;
  vec2 q = p + 1.4 * vec2(fbm(p + vec2(t, 0.0)), fbm(p + vec2(5.2, -t)));
  // Stream lines of constant width, whatever the warp does to their spacing.
  float phase = (q.x * 1.2 + q.y * 0.55) * 1.3 - u_time * 0.08;
  float width = fwidth(phase);
  float off = abs(fract(phase) - 0.5);
  float line = 1.0 - smoothstep(width * 0.6, width * 1.8, off);
  float haze = fbm(q * 1.3 + t);
  // A glint sweeping across the streams while the agent works.
  float glint = exp(-pow((uv.x - (fract(u_time * 0.05) * 1.6 - 0.3)) * 6.0, 2.0)) * u_working;
  float white = line * (0.06 + 0.22 * glint) + 0.05 * haze;
  // Frosted glass over the same streams: they blur into soft light under a milky veil, a sheen
  // from the top left and, where the canvas is sharp enough to show it, a fine grain.
  // A fixed share of the stream spacing: a pixel-based width steps in 2×2 blocks once blurred.
  float soft = exp(-pow(off / 0.1, 2.0));
  float sheen = 0.05 * smoothstep(0.35, 1.0, (1.0 - uv.x) * 0.45 + uv.y * 0.55);
  float grain = u_ratio > 0.4 ? (fract(sin(dot(floor(gl_FragCoord.xy), vec2(12.9898, 78.233))) * 43758.5453) - 0.5) * 0.03 : 0.0;
  float frosted = soft * (0.05 + 0.18 * glint) + 0.04 * haze + 0.05 + sheen + grain;
  white = mix(white, max(frosted, 0.0), u_frost);
  color = vec4(vec3(white), white);
}`;

/** Frosted glass over the streams. Set to false to show them clear. */
const FROSTED = true;

/** The current behind a generation run. It flows while the agent works and stands still, without
 * the glint, when the run waits for review, is paused or has finished. */
export function GeneratingFlow({ working, className }: { working: boolean; className?: string }) {
  // Each frame repaints the page in the Linux web view (about 20% of a core at 8 fps), so the slow
  // drift runs there at a low rate and quarter resolution; GPU compositing elsewhere takes 30 fps.
  const [rate] = useState(() => softwareCompositing() ? { scale: 0.25, fps: 8 } : { scale: 0.5, fps: 30 });
  return (
    <div aria-hidden="true" className={cn("pointer-events-none", className)}>
      <ShaderCanvas key={working ? "working" : "resting"} fragment={FLOW} uniforms={{ u_working: working ? 1 : 0, u_frost: FROSTED ? 1 : 0 }}
        {...rate} still={12} until={working ? undefined : 0.05} />
    </div>
  );
}
