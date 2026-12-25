import { cn } from "cn";
import type { ThreadStatus } from "@/bindings/ThreadStatus";
import { t } from "@/i18n";
import { statusMeta, TONE_BG } from "@/lib/status";

/**
 * Status indicator; pulses while the agent is working. Pair it with a text label.
 * `count`: group chat, the dot carries how many agents are at work.
 */
export function StatusDot({ status, count, className }: { status: ThreadStatus; count?: number; className?: string }) {
  const meta = statusMeta(status);
  const bg = TONE_BG[meta.tone];
  if (meta.active && count) {
    return (
      <span
        role="img"
        aria-label={t("chat.groupRunning", { n: count })}
        title={t("chat.groupRunning", { n: count })}
        className={cn(
          "inline-flex h-4 min-w-4 shrink-0 items-center justify-center rounded-full px-1 text-[10px] leading-none font-semibold tabular-nums text-background",
          bg,
          className,
        )}
      >
        {count}
      </span>
    );
  }
  return (
    <span className={cn("relative inline-flex size-2 shrink-0", className)} aria-hidden>
      {meta.active && <span className={cn("absolute inset-0 animate-ping rounded-full opacity-60", bg)} />}
      <span className={cn("relative inline-flex size-2 rounded-full", bg)} />
    </span>
  );
}
