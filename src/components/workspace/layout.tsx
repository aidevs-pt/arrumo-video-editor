import { ArrowLeft } from "lucide-react";
import Link from "next/link";
import type { ComponentProps, ReactNode, Ref } from "react";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";

export function WorkspaceShell({ className, ...props }: ComponentProps<"main">) {
  return <main className={cn(
    "mx-auto max-w-[96rem] px-4 py-6 sm:px-9 sm:py-9 2xl:px-12",
    className,
  )} {...props} />;
}

/** The page title's type: wide, heavy Anybody. `compact` is for titles inside a page section. */
export const pageTitleClass = (size: "page" | "compact" = "page") => cn(
  // Long single words (Complementos, Definições) shrink with phone widths and then hyphenate.
  "wrap-break-word font-[850] outline-none [font-variation-settings:'wdth'_135]",
  size === "page" ? "text-[clamp(1.75rem,8.5vw,2.25rem)] sm:text-[clamp(2.25rem,5vw,3.25rem)]" : "text-[2rem]",
  // After the size: tailwind-merge drops a line height that comes before a font size.
  "leading-[1]",
);

/** A page's title, the sentence under it, and its actions (children), which wrap below the title
 * on narrow windows. Pass `headingRef` to move focus to the title on navigation. */
export function PageHeader({ title, description, before, headingRef, size = "page", className, children }: {
  title: ReactNode;
  description?: ReactNode;
  /** Shown above the title, such as a profile's colour mark. */
  before?: ReactNode;
  headingRef?: Ref<HTMLHeadingElement>;
  size?: "page" | "compact";
  className?: string;
  children?: ReactNode;
}) {
  return (
    <header className={cn("mb-6 flex flex-wrap items-center justify-between gap-x-5 gap-y-3", className)}>
      <div className="min-w-[min(100%,26rem)] flex-1">
        {before}
        <h1 ref={headingRef} tabIndex={headingRef ? -1 : undefined} className={pageTitleClass(size)}>{title}</h1>
        {description && <p className={cn("mt-2 max-w-[65ch] text-muted-foreground", size === "page" && "text-lg")}>{description}</p>}
      </div>
      {children && <div className="flex flex-wrap gap-2">{children}</div>}
    </header>
  );
}

export function WorkspaceColumns({ className, wideForm, ...props }: ComponentProps<"div"> & {
  wideForm?: boolean;
}) {
  return <div className={cn(
    "grid grid-cols-1 items-start gap-6 [&_h2]:mb-4 [&_h2]:text-[1.3125rem]",
    wideForm ? "min-[1080px]:grid-cols-[minmax(180px,1fr)_minmax(0,2fr)]"
      : "min-[1080px]:grid-cols-[minmax(0,1.5fr)_minmax(16rem,1fr)]",
    className,
  )} {...props} />;
}

export function WorkspaceForm({ className, ...props }: ComponentProps<"form">) {
  return <form className={cn(
    "rounded-xl border bg-workspace-panel p-4 sm:p-5",
    className,
  )} {...props} />;
}

export function WorkspaceRows({ className, compact, ...props }: ComponentProps<"ul"> & {
  compact?: boolean;
}) {
  return <ul className={cn(
    "m-0 list-none divide-y border-y bg-transparent p-0 [&>li]:wrap-anywhere",
    compact ? "[&>li]:py-1.5" : "[&>li]:py-[15px]",
    className,
  )} {...props} />;
}

/** The way back above a page's title: a link, or a button for steps inside one page. `onColor` is
 * for pages drawn on the agent colour. */
export function BackLink({ href, onClick, disabled, onColor, children }: {
  href?: string;
  onClick?: () => void;
  disabled?: boolean;
  onColor?: boolean;
  children: ReactNode;
}) {
  const content = <><ArrowLeft data-icon="inline-start" /><span className="truncate">{children}</span></>;
  const className = cn("mb-4 max-w-full self-start", !onColor && "-ms-3", onColor && "bg-white/12 text-white hover:bg-white/20 hover:text-white dark:bg-white/12 dark:hover:bg-white/20");
  return href
    ? <Button asChild variant="ghost" className={className}><Link href={href}>{content}</Link></Button>
    : <Button type="button" variant="ghost" className={className} disabled={disabled} onClick={onClick}>{content}</Button>;
}

/** The row above a page title: the back link at the start and the page's actions at the end, so
 * the title below can use the full width. */
export function BackRow({ back, children }: { back: ReactNode; children?: ReactNode }) {
  return (
    <div className="mb-4 flex flex-wrap items-center justify-between gap-3 *:mb-0">
      {back}
      {children && <div className="flex flex-wrap items-center gap-2">{children}</div>}
    </div>
  );
}

/** Placeholder shapes while a page or section loads, in the shape of what will arrive. */
export function LoadingShapes({ label, shape, className }: { label: string; shape: "text" | "tiles" | "cards" | "rows" | "page"; className?: string }) {
  return (
    <div role="status" aria-label={label} className={cn("flex flex-col gap-4", className)}>
      {shape === "page" && <>
        <Skeleton className="h-2 w-20" />
        <Skeleton className="h-12 w-[min(32rem,80%)]" />
        <Skeleton className="h-5 w-[min(24rem,70%)]" />
        <Skeleton className="mt-6 h-10 w-full" />
      </>}
      {shape === "text" && ["w-full", "w-11/12", "w-4/5", "w-2/3"].map((width) => <Skeleton key={width} className={cn("h-4", width)} />)}
      {shape === "tiles" && <div className="grid grid-cols-[repeat(auto-fill,minmax(8.5rem,1fr))] gap-4">
        {[0, 1, 2, 3, 4, 5, 6, 7].map((index) => <div key={index} className="flex flex-col gap-2"><Skeleton className="aspect-[4/3] rounded-thumb" /><Skeleton className="h-4 w-2/3" /></div>)}
      </div>}
      {(shape === "cards" || shape === "page") && <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        {[0, 1, 2].map((index) => <Skeleton key={index} className="h-40 rounded-xl" />)}
      </div>}
      {shape === "rows" && <div className="flex flex-col divide-y">
        {[0, 1, 2].map((index) => <div key={index} className="flex items-center gap-4 py-4">
          <Skeleton className="aspect-video w-28 shrink-0 rounded-thumb sm:w-40" />
          <div className="flex flex-1 flex-col gap-2"><Skeleton className="h-5 w-1/2" /><Skeleton className="h-4 w-1/3" /></div>
        </div>)}
      </div>}
    </div>
  );
}
