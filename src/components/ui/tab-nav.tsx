"use client";

import { motion } from "motion/react";
import Link from "next/link";
import { type ReactNode, useId } from "react";
import { cn } from "@/lib/utils";

export type TabNavItem = { id: string; href: string; label: ReactNode; current: boolean };

/** A row of page tabs that are links. The underline slides from the old tab to the new one;
 * reduced motion moves it at once. Narrow windows scroll the row sideways. */
export function TabNav({ label, items, className }: { label: string; items: TabNavItem[]; className?: string }) {
  const underline = useId();
  return (
    <div className={cn("relative before:absolute before:inset-x-0 before:bottom-0 before:h-px before:bg-border", className)}>
      {/* layoutScroll: the underline measures from the right place when the row is scrolled. */}
      <motion.nav layoutScroll aria-label={label} className="relative z-[1] flex gap-x-1 scroll-fade-x overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        {items.map((item) => (
          <Link key={item.id} href={item.href} aria-current={item.current ? "page" : undefined}
            className={cn("relative inline-flex min-h-11 shrink-0 items-center gap-2 rounded-t-md px-3 font-semibold text-muted-foreground transition-colors duration-150 hover:text-foreground",
              item.current && "text-foreground")}>
            {item.label}
            {item.current && (
              <motion.span layoutId={underline} aria-hidden="true" className="absolute inset-x-1.5 bottom-0 h-[3px] rounded-full bg-primary"
                transition={{ type: "spring", bounce: 0.15, duration: 0.35 }} />
            )}
          </Link>
        ))}
      </motion.nav>
    </div>
  );
}
