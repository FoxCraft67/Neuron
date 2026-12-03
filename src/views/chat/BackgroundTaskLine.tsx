import { memo } from "react";
import { cn } from "cn";
import type { ChatItem } from "@/bindings/ChatItem";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { t } from "@/i18n";
import { asObject, str } from "./json";

type ToolItem = Extract<ChatItem, { kind: "tool" }>;

const MAX_LABEL_LEN = 120;

function compactLabel(raw: string): string {
  const singleLine = raw.replace(/\s+/g, " ").trim();
  if (singleLine.length <= MAX_LABEL_LEN) return singleLine;
  return `${singleLine.slice(0, MAX_LABEL_LEN - 1).trimEnd()}…`;
}

function backgroundTaskLabel(item: ToolItem): string {
  const obj = asObject(item.input);
  const description = str(obj, "description")?.trim();
  if (description) return compactLabel(description);
  const command = str(obj, "command")?.trim();
  if (command) return compactLabel(command);
  const prompt = str(obj, "prompt")?.trim();
  if (prompt) return compactLabel(prompt);
  const activity = item.activity?.trim();
  if (activity) return compactLabel(activity);
  return "";
}

/** Compact system line at the end of the timeline for a tool call still running in the background. */
export const BackgroundTaskLine = memo(function BackgroundTaskLine({
  item,
  fresh,
  onJump,
}: {
  item: ToolItem;
  fresh: boolean;
  onJump: (toolId: string) => void;
}) {
  const label = backgroundTaskLabel(item);
  const text = label
    ? t("chat.backgroundTaskRunningWithLabel", { label })
    : t("chat.backgroundTaskRunning");

  return (
    <button
      type="button"
      onClick={() => onJump(item.id)}
      title={t("chat.backgroundTaskJump")}
      className={cn(
        "flex w-fit max-w-full min-w-0 items-start gap-2 rounded-md py-1 text-left text-xs text-muted-foreground",
        "transition-colors duration-150 hover:text-foreground",
        "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
        fresh && "animate-in fade-in-0 duration-150",
      )}
    >
      <span className="mt-0.5 flex size-3.5 shrink-0 items-center justify-center" aria-hidden>
        <span className="size-1.5 rounded-full bg-live animate-pulse" />
      </span>
      <span className="min-w-0 flex-1 wrap-anywhere">{text}</span>
      <span className="inline-flex shrink-0 items-center gap-1.5">
        <span aria-hidden className="text-muted-foreground/60">
          ·
        </span>
        <LiveTimer startedAt={item.startedAt} className="text-live" />
      </span>
    </button>
  );
});
