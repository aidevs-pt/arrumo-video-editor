"use client";

import { type ReactNode, useEffect, useRef, useState } from "react";
import { cn } from "@/lib/utils";

const VERTEX = `#version 300 es
in vec2 position;
void main() { gl_Position = vec4(position, 0.0, 1.0); }`;

export type ShaderUniforms = Record<string, number | [number, number] | [number, number, number] | [number, number, number, number]>;

/** A full-size canvas running one fragment shader. It renders at a fraction of the device
 * resolution, caps the frame rate, stops while the window is hidden, and draws a single still
 * frame when motion is reduced. Without WebGL2 it renders `fallback`.
 *
 * The shader receives `u_resolution` (render pixels), `u_ratio` (render pixels per CSS pixel),
 * `u_time` (seconds) and every entry of `uniforms`.
 * Write the colour to `out vec4 color`. */
export function ShaderCanvas({ fragment, uniforms = {}, scale = 0.5, fps = 30, still = 2, until, redraw, fallback = null, className }: {
  fragment: string;
  uniforms?: ShaderUniforms;
  /** Render size relative to the CSS size times the device pixel ratio. */
  scale?: number;
  fps?: number;
  /** The time, in seconds, of the frame shown when motion is reduced. */
  still?: number;
  /** Stop after this many seconds and keep the last frame; for animations that come to rest. */
  until?: number;
  /** A frame at rest is drawn again when this changes, with the current uniforms. */
  redraw?: string | number;
  /** Shown instead when WebGL2 is missing or the shader does not compile. */
  fallback?: ReactNode;
  className?: string;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const live = useRef(uniforms);
  const repaint = useRef<() => void>(() => {});
  const [failed, setFailed] = useState(false);
  live.current = uniforms;

  useEffect(() => {
    const element = canvas.current;
    // A canvas that comes to rest keeps its last frame: WebKitGTK otherwise drops it on the next
    // page repaint and the canvas turns transparent.
    const gl = element?.getContext("webgl2", { alpha: true, antialias: false, depth: false, premultipliedAlpha: true, preserveDrawingBuffer: until !== undefined });
    const program = gl && link(gl, fragment);
    if (!element || !gl || !program) {
      setFailed(true);
      return;
    }
    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const position = gl.getAttribLocation(program, "position");
    gl.enableVertexAttribArray(position);
    gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
    gl.useProgram(program);
    const locations = new Map<string, WebGLUniformLocation | null>();
    const at = (name: string) => {
      if (!locations.has(name)) locations.set(name, gl.getUniformLocation(program, name));
      return locations.get(name) ?? null;
    };

    const reduced = () => document.documentElement.hasAttribute("data-reduce-motion")
      || matchMedia("(prefers-reduced-motion: reduce)").matches;
    let frame = 0;
    let last = 0;
    let ratio = 1;
    const start = performance.now();

    function resize() {
      if (!element) return;
      ratio = Math.min(window.devicePixelRatio || 1, 2) * scale;
      const width = Math.max(1, Math.round(element.clientWidth * ratio));
      const height = Math.max(1, Math.round(element.clientHeight * ratio));
      if (element.width !== width || element.height !== height) {
        element.width = width;
        element.height = height;
      }
    }

    function draw(seconds: number) {
      if (!element || !gl) return;
      resize();
      gl.viewport(0, 0, element.width, element.height);
      gl.uniform2f(at("u_resolution"), element.width, element.height);
      gl.uniform1f(at("u_time"), seconds);
      gl.uniform1f(at("u_ratio"), ratio);
      for (const [name, value] of Object.entries(live.current)) {
        const location = at(name);
        if (typeof value === "number") gl.uniform1f(location, value);
        else if (value.length === 2) gl.uniform2fv(location, value);
        else if (value.length === 3) gl.uniform3fv(location, value);
        else gl.uniform4fv(location, value);
      }
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }

    function tick(now: number) {
      const seconds = (now - start) / 1000;
      if (until !== undefined && seconds >= until) {
        draw(until);
        return;
      }
      frame = requestAnimationFrame(tick);
      if (now - last < 1000 / fps) return;
      last = now;
      draw(seconds);
    }

    function run() {
      cancelAnimationFrame(frame);
      if (document.hidden) return;
      if (reduced()) draw(still);
      else frame = requestAnimationFrame(tick);
    }

    const resting = () => reduced() || (until !== undefined && (performance.now() - start) / 1000 >= until);
    repaint.current = () => { if (resting()) draw(reduced() ? still : until ?? still); };
    const observer = new ResizeObserver(() => repaint.current());
    observer.observe(element);
    const motion = new MutationObserver(run);
    motion.observe(document.documentElement, { attributes: true, attributeFilter: ["data-reduce-motion"] });
    document.addEventListener("visibilitychange", run);
    run();
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      motion.disconnect();
      document.removeEventListener("visibilitychange", run);
      repaint.current = () => {};
      gl.deleteBuffer(buffer);
      gl.deleteProgram(program);
    };
  }, [fragment, scale, fps, still, until]);

  useEffect(() => repaint.current(), [redraw]);

  if (failed) return fallback;
  return <canvas ref={canvas} aria-hidden="true" className={cn("pointer-events-none block size-full", className)} />;
}

function link(gl: WebGL2RenderingContext, fragment: string) {
  const program = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, fragment]] as const) {
    const shader = gl.createShader(type);
    if (!shader) return null;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      console.warn(gl.getShaderInfoLog(shader));
      return null;
    }
    gl.attachShader(program, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(program);
  return gl.getProgramParameter(program, gl.LINK_STATUS) ? program : null;
}
