"use client";

import { motion } from "motion/react";

/** Classes for a sidebar link whose active state is drawn by NavPill. The label changes colour as
 * the pill arrives under it, not when it sets off, so it never sits light on light or dark on dark:
 * the new link waits for the pill, the old one lets go soon after it leaves. */
export const navItemClass = "relative isolate h-9 rounded-lg pe-3 transition-[width,height,padding,color] duration-150 delay-[40ms] data-active:delay-[140ms] motion-reduce:transition-none data-active:font-bold data-active:text-sidebar-primary-foreground data-active:hover:bg-transparent data-active:hover:text-sidebar-primary-foreground";

/** The light pill behind the active sidebar link. There is one per sidebar, so it slides from the
 * old link to the new one; reduced motion moves it at once. */
export function NavPill({ active }: { active: boolean }) {
  if (!active) return null;
  return (
    <motion.span layoutId="sidebar-nav-pill" aria-hidden="true"
      className="absolute inset-0 -z-10 rounded-lg bg-sidebar-primary shadow-[0_1px_2px_oklch(12%_.09_268/25%)]"
      transition={{ type: "spring", bounce: 0.18, duration: 0.38 }} />
  );
}
