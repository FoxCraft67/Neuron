import { useCallback, useEffect, useMemo, useState } from "react";
import { cn } from "cn";
import type { ChatItem } from "@/bindings/ChatItem";
import type { GroupMember } from "@/bindings/GroupMember";
import { AgentAccessNotice } from "@/components/chat/AgentAccessNotice";
import { MentionContext } from "@/components/markdown/mentions";
import { useScrollRoot } from "@/components/shell/ScrollRoot";
import { ChatLogo } from "@/components/ui/ChatLogo";
import { t } from "@/i18n";
import { deviceOfThread } from "@/lib/deviceRouting";
import { GROUP_AGENTS, type MentionTarget } from "@/lib/group";
import { IS_PHONE_APP } from "@/lib/platform";
import { statusMeta } from "@/lib/status";
import { useChat } from "@/stores/chat";
import { useLive } from "@/stores/live";
import { Composer } from "../Composer";
import { HistoryError } from "../HistoryError";
import { PlanFollowUp } from "../PlanFollowUp";
import { ThreadHeader } from "../ThreadHeader";
import { Timeline } from "../Timeline";
import { TimelineSkeleton } from "../TimelineSkeleton";
import { useStickToBottom } from "../useStickToBottom";
import { useStopOnEscape } from "../useStopOnEscape";
import { GroupMembersBar } from "./GroupMembersBar";
import { MemberLiveCard } from "./MemberLiveCard";
import "../chat.css";

const EMPTY_ITEMS: ChatItem[] = [];
const EMPTY_MEMBERS: GroupMember[] = [];

/** `agent handle` lines, as compared between renders (a new array would parse every message again). */
function mentionTargets(names: string): MentionTarget[] {
  return names.split("\n").flatMap((line) => {
    const [agent, handle] = line.split(" ");
    const kind = GROUP_AGENTS.find((a) => a === agent);
    return kind && handle ? [{ agent: kind, handle }] : [];
  });
}

/** A conversation between the user and several agents: one thread, the work of each one folded. */
export function GroupChatView({ threadId, onBack }: { threadId: string; onBack?: () => void }) {
  const thread = useChat((s) => s.threads[threadId]);
  const status = useLive((s) => s.threads[threadId]?.status ?? "idle");
  const agent = useLive((s) => s.threads[threadId]?.agent ?? "claude_code");
  const group = useLive((s) => s.threads[threadId]?.group ?? null);
  const projectId = useLive((s) => s.threads[threadId]?.projectId ?? null);
  const planMode = useLive((s) => s.threads[threadId]?.permissionMode === "plan");
  const active = statusMeta(status).active;
  const members = group?.members ?? EMPTY_MEMBERS;
  const working = members.filter((m) => statusMeta(m.status).active);

  const scrollRoot = useScrollRoot();
  const [contentEl, setContentEl] = useState<HTMLDivElement | null>(null);
  const { showPill, scrollToBottom } = useStickToBottom(scrollRoot, contentEl);
  const confirmStop = useStopOnEscape(threadId, active);

  useEffect(() => {
    void useChat.getState().load(threadId);
  }, [threadId]);

  const loaded = thread?.loaded ?? false;
  const items = thread?.items ?? EMPTY_ITEMS;
  // Names used so far included: a participant is renamed when its model changes.
  const names = [
    ...new Set([
      ...members.map((m) => `${m.agent} ${m.handle}`),
      ...items.flatMap((i) => (i.kind === "group_post" ? [`${i.author.agent} ${i.author.handle}`] : [])),
    ]),
  ].join("\n");
  const targets = useMemo(() => mentionTargets(names), [names]);
  useEffect(() => {
    if (loaded) scrollToBottom(false);
  }, [threadId, loaded, scrollToBottom]);
  const toBottom = useCallback(() => scrollToBottom(true), [scrollToBottom]);
  const bar = useMemo(() => <GroupMembersBar threadId={threadId} />, [threadId]);
  const isLocal = !IS_PHONE_APP && deviceOfThread(threadId) === null;

  return (
    <div className="flex min-h-full min-w-0 flex-col gap-4 px-4 md:px-6">
      <ThreadHeader threadId={threadId} onBack={onBack} />
      <div
        ref={setContentEl}
        className={cn(
          "relative mx-auto flex w-full min-w-0 max-w-3xl flex-col gap-5",
          loaded && items.length > 0 ? "mb-auto" : "flex-1",
        )}
      >
        {!loaded && thread?.error ? (
          <HistoryError threadId={threadId} error={thread.error} />
        ) : !loaded ? (
          <TimelineSkeleton />
        ) : items.length === 0 ? (
          <div className="my-auto flex flex-col items-center justify-center py-12 text-center">
            <ChatLogo agent={agent} group={group} size={32} className="gap-2" />
            <h2 className="mt-3 text-base font-semibold text-foreground">{t("chat.emptyTitle")}</h2>
            <p className="mt-1 text-sm text-muted-foreground">{t("chat.groupEmptyHint")}</p>
          </div>
        ) : (
          <MentionContext value={targets}>
            <Timeline items={items} threadId={threadId} agent={agent} active={active} />
          </MentionContext>
        )}
        {loaded && working.length > 0 && (
          <div className="flex min-w-0 flex-col gap-2">
            {working.map((m) => (
              <MemberLiveCard key={m.threadId} member={m} />
            ))}
          </div>
        )}
        {loaded && planMode && status === "done" && items.at(-1)?.kind === "group_post" && (
          <PlanFollowUp threadId={threadId} />
        )}
      </div>

      {isLocal && [...new Set(members.map((m) => m.agent))].map((a) => <AgentAccessNotice key={a} agent={a} />)}

      <Composer
        threadId={threadId}
        projectId={projectId}
        active={active}
        onSent={toBottom}
        showPill={showPill}
        onPillClick={toBottom}
        placeholder={t("chat.groupPlaceholder")}
        above={bar}
        stopConfirm={confirmStop}
      />
    </div>
  );
}
