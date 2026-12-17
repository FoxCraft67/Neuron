import { cn } from "cn";
import type { ThreadStatus } from "@/bindings/ThreadStatus";
import { statusMeta, TONE_BG } from "@/lib/status";

/** Status indicator; pulses while the agent is working. Pair it with a text label. */
export function StatusDot({ status, className }: { status: ThreadStatus; className?: string }) {
  const meta = statusMeta(status);
  const bg = TONE_BG[meta.tone];
  return (
    <span className={cn("relative inline-flex size-2 shrink-0", className)} aria-hidden>
      {meta.active && <span className={cn("absolute inset-0 animate-ping rounded-full opacity-60", bg)} />}
      <span className={cn("relative inline-flex size-2 rounded-full", bg)} />
    </span>
  );
}
