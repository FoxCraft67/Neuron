import { memo } from "react";
import { CircleAlert, Info, RotateCcw, TriangleAlert } from "lucide-react";
import { cn } from "cn";
import type { ChatItem } from "@/bindings/ChatItem";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import { useLive } from "@/stores/live";
import { resumeGroup } from "./groupActions";

type NoticeItem = Extract<ChatItem, { kind: "group_notice" }>;

const LOOK = {
  info: { icon: Info, className: "text-muted-foreground" },
  warn: { icon: TriangleAlert, className: "text-warn" },
  error: { icon: CircleAlert, className: "text-destructive" },
} as const;

/** A line of Neuron in the conversation: an agent failed, two agents wrote the same file… */
export const GroupNotice = memo(function GroupNotice({ item, threadId }: { item: NoticeItem; threadId: string }) {
  const { icon: Icon, className } = LOOK[item.level];
  const failed = useLive(
    (s) =>
      item.level === "error" &&
      s.threads[threadId]?.group?.members.find((m) => m.threadId === item.author?.threadId)?.status === "error",
  );
  return (
    <div role="status" className="flex min-w-0 items-start gap-2 rounded-xl border bg-card px-3 py-2 text-sm">
      <Icon className={cn("mt-0.5 size-4 shrink-0", className)} aria-hidden />
      <p className="min-w-0 flex-1 wrap-anywhere whitespace-pre-wrap text-muted-foreground select-text">
        {item.level === "error" && item.author && (
          <span className="font-medium text-foreground">{item.author.handle} · </span>
        )}
        {item.text}
      </p>
      {failed && item.author && (
        <Button
          variant="outline"
          size="sm"
          className="h-7 shrink-0"
          onClick={() => item.author && void resumeGroup(threadId, item.author.threadId)}
        >
          <RotateCcw />
          {t("chat.groupRetry")}
        </Button>
      )}
    </div>
  );
});
