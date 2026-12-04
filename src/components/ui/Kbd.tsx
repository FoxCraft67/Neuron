import type { ReactNode } from "react";
import { cn } from "cn";

const isMac = typeof navigator !== "undefined" && navigator.platform.toLowerCase().includes("mac");

/** Platform-aware modifier label. */
export const MOD_LABEL = isMac ? "⌘" : "Ctrl";

export function Kbd({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <kbd
      className={cn(
        "inline-flex h-5 min-w-5 items-center justify-center rounded-sm border border-border bg-muted px-1.5 font-mono text-[10px] font-medium leading-none text-muted-foreground",
        className,
      )}
    >
      {children}
    </kbd>
  );
}
