"use client";

import { usePathname, useSearchParams } from "next/navigation";
import { useEffect, useRef } from "react";

const KEY = "arrumo.sheet-scroll:";

/** From tablet width up the page sheet scrolls instead of the window, so its frame and rounded
 * corners stay put. Back and forward return to where the person left each page, as the window
 * did; Next.js resets the scroll itself on other navigations. */
export function useSheetScroll<T extends HTMLElement>() {
  const sheet = useRef<T>(null);
  const popped = useRef(false);
  const pathname = usePathname();
  const query = useSearchParams().toString();

  useEffect(() => {
    const element = sheet.current;
    if (!element) return;
    let frame = 0;
    const save = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        try { sessionStorage.setItem(KEY + location.pathname + location.search, String(Math.round(element.scrollTop))); } catch {}
      });
    };
    const pop = () => { popped.current = true; };
    element.addEventListener("scroll", save, { passive: true });
    window.addEventListener("popstate", pop);
    return () => {
      cancelAnimationFrame(frame);
      element.removeEventListener("scroll", save);
      window.removeEventListener("popstate", pop);
    };
  }, []);

  useEffect(() => {
    const element = sheet.current;
    if (!element || !popped.current) return;
    popped.current = false;
    let saved = 0;
    try { saved = Number(sessionStorage.getItem(KEY + location.pathname + location.search)) || 0; } catch {}
    if (!saved) return;
    // Pages load their data after they mount: wait up to a second for the page to grow tall enough.
    const until = performance.now() + 1000;
    let frame = 0;
    const restore = () => {
      if (element.scrollHeight - element.clientHeight >= saved || performance.now() > until) element.scrollTop = saved;
      else frame = requestAnimationFrame(restore);
    };
    frame = requestAnimationFrame(restore);
    return () => cancelAnimationFrame(frame);
  }, [pathname, query]);

  return sheet;
}
