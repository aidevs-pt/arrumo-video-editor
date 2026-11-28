"use client";

import { LATTICE_GLSL, LATTICE_THEMES, LATTICE_TILE } from "@/components/glass/azulejo";
import { ShaderCanvas } from "@/components/glass/shader-canvas";
import { useAppearance } from "@/lib/appearance";
import { useEffect, useRef, useState } from "react";

// Frosted glass for the sidebar pane: the window's lattice as it lies behind the pane, blurred
// into a faint glow under a milky lift and a fine grain. Drawn in the pane rather than with
// backdrop-filter, which the Linux web view accepts but never paints. u_origin is the pane's
// bottom left in the window and u_window the window size, both in CSS pixels.
const FROST = `#version 300 es
precision highp float;
uniform float u_ratio;
uniform vec2 u_origin;
uniform vec2 u_window;
uniform vec3 u_top;
uniform vec3 u_bottom;
uniform vec3 u_line;
uniform float u_strength;
out vec4 color;
${LATTICE_GLSL}

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }

void main() {
  vec2 css = gl_FragCoord.xy / u_ratio;
  vec2 win = css + u_origin;
  vec2 uv = win / u_window;
  vec2 p = win / ${LATTICE_TILE.toFixed(1)};
  float glow = exp(-pow(lattice(p) * ${LATTICE_TILE.toFixed(1)} / 14.0, 2.0));
  vec3 base = mix(u_bottom, u_top, smoothstep(0.0, 1.0, uv.y * 0.85 + uv.x * 0.15));
  vec3 frosted = mix(base, u_line, 0.08 + glow * u_strength * 0.3);
  frosted += (hash(floor(css * 1.5)) - 0.5) * 0.02;
  color = vec4(frosted, 1.0);
}`;

/** The frosted layer of the floating sidebar. Without WebGL2 the pane keeps its tinted glass. */
export function SidebarFrost() {
  const { dark } = useAppearance();
  const box = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<[number, number, number, number]>();
  useEffect(() => {
    const element = box.current;
    if (!element) return;
    const measure = () => {
      const rect = element.getBoundingClientRect();
      // The phone sheet hides the layer: no canvas for a box that is not shown.
      if (!rect.width) return setPlace(undefined);
      const next: [number, number, number, number] = [rect.left, window.innerHeight - rect.bottom, window.innerWidth, window.innerHeight];
      setPlace((current) => current && current.every((value, index) => Math.abs(value - next[index]) < 0.5) ? current : next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    window.addEventListener("resize", measure);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, []);
  return (
    <div ref={box} aria-hidden="true" className="pointer-events-none absolute inset-0 -z-10 overflow-hidden rounded-[inherit] max-md:hidden">
      {place && <ShaderCanvas key={dark ? "dark" : "light"} fragment={FROST} scale={0.5} still={0} until={0} redraw={place.join()}
        uniforms={{ ...LATTICE_THEMES[dark ? "dark" : "light"], u_origin: [place[0], place[1]], u_window: [place[2], place[3]] }} />}
      {/* The glass edge highlight, which the layer would otherwise cover. */}
      <div className="absolute inset-0 rounded-[inherit] shadow-[inset_0_1px_0_var(--glass-highlight)]" />
    </div>
  );
}
