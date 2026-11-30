import { cn } from "@/lib/utils";

/** A profile's color as a small square marker; a dashed outline when the profile has none. */
export function ProfileSwatch({ color, className }: { color?: string | null; className?: string }) {
  return <span aria-hidden="true"
    className={cn("inline-block size-3 shrink-0 rounded-xs", !color && "border border-dashed border-current opacity-50", className)}
    style={color ? { backgroundColor: color } : undefined} />;
}
