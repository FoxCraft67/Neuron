import { memo, useEffect, useMemo, useState } from "react";
import { ChevronDown, Square } from "lucide-react";
import { cn } from "cn";
import type { ChatItem } from "@/bindings/ChatItem";
import type { GroupMember } from "@/bindings/GroupMember";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { t } from "@/i18n";
import { describeStatus, statusMeta, TONE_TEXT } from "@/lib/status";
import { stripSummaryLine } from "@/lib/turnSummary";
import { useChat } from "@/stores/chat";
import { useLive } from "@/stores/live";
import { PermissionCard } from "../PermissionCard";
import { PlanApproval } from "../PlanApproval";
import { QuestionCard } from "../QuestionCard";
import { Timeline } from "../Timeline";

const EMPTY: ChatItem[] = [];

/**
 * An agent at work: one line (what it is doing, since when), its last words, and its steps on demand. What it needs
 * from the user (approval, question, plan) always shows.
 */
export const MemberLiveCard = memo(function MemberLiveCard({ member }: { member: GroupMember }) {
  const id = member.threadId;
  const live = useLive((s) => s.threads[id]);
  const present = useChat((s) => id in s.threads);
  const items = useChat((s) => s.threads[id]?.items ?? EMPTY);
  const [open, setOpen] = useState(false);

  // Its own chat feeds the card; loaded again when the cache dropped it (reconnection of a paired computer).
  useEffect(() => {
    if (!present) void useChat.getState().load(id);
  }, [id, present]);

  // This turn only: what follows the messages it was handed.
  const turn = useMemo(() => items.slice(items.findLastIndex((i) => i.kind === "user") + 1), [items]);
  const pending = turn.filter((i) => i.kind === "permission" && i.state === "pending");
  const words = useMemo(() => {
    const last = turn.findLast((i) => i.kind === "text");
    return last?.kind === "text" ? stripSummaryLine(last.text).trim() : "";
  }, [turn]);

  const status = live?.status ?? member.status;
  const { tone } = statusMeta(status);

  return (
    <section
      aria-label={member.handle}
      className="flex min-w-0 flex-col gap-2 rounded-xl border bg-card px-3 py-2 animate-in fade-in-0 slide-in-from-bottom-1 duration-200"
    >
      <div className="flex min-w-0 items-center gap-2">
        <AgentLogo agent={member.agent} size={15} className="shrink-0" />
        <span className="shrink-0 text-sm font-semibold text-foreground">{member.handle}</span>
        <span className={cn("min-w-0 flex-1 truncate text-xs", TONE_TEXT[tone])}>
          {describeStatus(status, live?.detail)}
        </span>
        {live && <LiveTimer startedAt={live.runStartedAt} className="shrink-0 text-xs text-muted-foreground" />}
        <Button
          variant="ghost"
          size="icon"
          className="size-6 shrink-0 text-muted-foreground"
          aria-expanded={open}
          aria-label={t(open ? "chat.groupHideSteps" : "chat.groupShowSteps", { name: member.handle })}
          title={t(open ? "chat.groupHideSteps" : "chat.groupShowSteps", { name: member.handle })}
          onClick={() => setOpen(!open)}
        >
          <ChevronDown className={cn("size-3.5 transition-transform duration-150", open && "rotate-180")} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className="size-6 shrink-0 text-muted-foreground hover:text-destructive"
          aria-label={t("chat.groupStopOne", { name: member.handle })}
          title={t("chat.groupStopOne", { name: member.handle })}
          onClick={() => void useChat.getState().stop(id)}
        >
          <Square className="size-3 fill-current" />
        </Button>
      </div>
      {open ? (
        turn.length > 0 && (
          <div className="flex min-w-0 flex-col gap-3 border-t pt-3">
            <Timeline items={turn} threadId={id} agent={member.agent} active embedded />
          </div>
        )
      ) : (
        <>
          {words && <p className="line-clamp-2 text-sm wrap-anywhere text-muted-foreground">{words}</p>}
          {pending.map((item) =>
            item.kind !== "permission" ? null : item.toolName === "ExitPlanMode" ? (
              <PlanApproval key={item.id} item={item} threadId={id} />
            ) : item.toolName === "AskUserQuestion" ? (
              <QuestionCard key={item.id} item={item} threadId={id} />
            ) : (
              <PermissionCard key={item.id} item={item} threadId={id} />
            ),
          )}
        </>
      )}
    </section>
  );
});
