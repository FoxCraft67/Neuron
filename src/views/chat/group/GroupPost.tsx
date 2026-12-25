import { memo, useMemo } from "react";
import type { ChatItem } from "@/bindings/ChatItem";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { locale } from "@/i18n";
import { AssistantText } from "../AssistantText";
import { MemberWork } from "./MemberWork";

type PostItem = Extract<ChatItem, { kind: "group_post" }>;

/** A participant's message: who, when, what it says, and what it did to get there (folded). */
export const GroupPost = memo(function GroupPost({
  item,
  threadId,
  fresh,
}: {
  item: PostItem;
  threadId: string;
  fresh: boolean;
}) {
  const text = useMemo(() => ({ kind: "text" as const, id: item.id, text: item.text, streaming: false }), [item.id, item.text]);
  const time = new Date(item.ts).toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" });

  return (
    <article aria-label={item.author.handle} className="flex min-w-0 gap-3">
      <span className="flex size-7 shrink-0 items-center justify-center rounded-lg border bg-card">
        <AgentLogo agent={item.author.agent} size={15} />
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <div className="flex h-7 min-w-0 items-center gap-2">
          <span className="truncate text-sm font-semibold text-foreground">{item.author.handle}</span>
          <time className="shrink-0 text-xs text-muted-foreground tabular-nums">{time}</time>
        </div>
        {item.text.trim() !== "" && <AssistantText item={text} fresh={fresh} threadId={threadId} />}
        {item.work && item.work.tools > 0 && <MemberWork author={item.author} work={item.work} />}
      </div>
    </article>
  );
});
