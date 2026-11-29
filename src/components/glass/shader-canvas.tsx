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
 * `u_time` (seconds), `u_speed` (0 at rest to 1 playing) and every entry of `uniforms`.
 * Write the colour to `out vec4 color`. */
/** Where each shader's time stood when its canvas went away, so the next one carries on from there. */
const resumeAt = new Map<string, number>();

export function ShaderCanvas({ fragment, uniforms = {}, scale = 0.5, fps = 30, still = 2, until, playing = true, redraw, fallback = null, className }: {
  fragment: string;
  uniforms?: ShaderUniforms;
  /** Render size relative to the CSS size times the device pixel ratio. */
  scale?: number;
  fps?: number;
  /** The time, in seconds, of the frame shown when motion is reduced. */
  still?: number;
  /** Stop after this many seconds and keep the last frame; for animations that come to rest. */
  until?: number;
  /** False slows the animation to a stop and holds that frame; true starts it again from there.
   * Changing it never jumps to another frame. */
  playing?: boolean;
  /** A frame at rest is drawn again when this changes, with the current uniforms. */
  redraw?: string | number;
  /** Shown instead when WebGL2 is missing or the shader does not compile. */
  fallback?: ReactNode;
  className?: string;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const live = useRef(uniforms);
  const repaint = useRef<() => void>(() => {});
  const wake = useRef<() => void>(() => {});
  const play = useRef(playing);
  play.current = playing;
  const [failed, setFailed] = useState(false);
  live.current = uniforms;

  useEffect(() => {
    const element = canvas.current;
    // A canvas that comes to rest keeps its last frame: WebKitGTK otherwise drops it on the next
    // page repaint and the canvas turns transparent.
    const gl = element?.getContext("webgl2", { alpha: true, antialias: false, depth: false, premultipliedAlpha: true, preserveDrawingBuffer: true });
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
    let previous = 0;
    let ratio = 1;
    // Shader time advances at `speed`, which eases toward 1 while playing and toward 0 at rest.
    let time = resumeAt.get(fragment) ?? (play.current ? 0 : still);
    let speed = play.current ? 1 : 0;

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
      gl.uniform1f(at("u_speed"), speed);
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

    const finished = () => until !== undefined && time >= until;
    const stopped = () => !play.current && speed === 0;
    function tick(now: number) {
      const step = previous ? Math.min((now - previous) / 1000, 0.1) : 0;
      previous = now;
      speed += ((play.current ? 1 : 0) - speed) * (1 - Math.exp(-step / 0.4));
      if (!play.current && speed < 0.004) speed = 0;
      time += step * speed;
      if (finished() || stopped()) {
        if (finished()) time = until!;
        draw(time);
        return;
      }
      frame = requestAnimationFrame(tick);
      if (now - last < 1000 / fps) return;
      last = now;
      draw(time);
    }

    function run() {
      cancelAnimationFrame(frame);
      previous = 0;
      if (document.hidden) return;
      if (reduced()) draw(still);
      else if (finished() || stopped()) draw(time);
      else frame = requestAnimationFrame(tick);
    }
    wake.current = run;

    const resting = () => reduced() || finished() || stopped();
    repaint.current = () => { if (resting()) draw(reduced() ? still : time); };
    const observer = new ResizeObserver(() => repaint.current());
    observer.observe(element);
    const motion = new MutationObserver(run);
    motion.observe(document.documentElement, { attributes: true, attributeFilter: ["data-reduce-motion"] });
    document.addEventListener("visibilitychange", run);
    run();
    return () => {
      cancelAnimationFrame(frame);
      if (until === undefined) resumeAt.set(fragment, time);
      wake.current = () => {};
      observer.disconnect();
      motion.disconnect();
      document.removeEventListener("visibilitychange", run);
      repaint.current = () => {};
      gl.deleteBuffer(buffer);
      gl.deleteProgram(program);
    };
  }, [fragment, scale, fps, still, until]);

  useEffect(() => repaint.current(), [redraw]);
  useEffect(() => wake.current(), [playing]);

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
