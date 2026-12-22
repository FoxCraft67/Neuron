import { useCallback, useEffect, useRef, useState } from "react";
import { cn } from "cn";
import { XCircle } from "lucide-react";
import { AgentAccessNotice } from "@/components/chat/AgentAccessNotice";
import { AgentLogo } from "@/components/ui/AgentLogo";
import type { ChatItem } from "@/bindings/ChatItem";
import { useScrollRoot } from "@/components/shell/ScrollRoot";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { useHotkey } from "@/hooks/useHotkey";
import { deviceOfThread } from "@/lib/deviceRouting";
import { DISMISSIBLE_OVERLAY_SELECTOR } from "@/lib/mobileBackStack";
import { IS_PHONE_APP } from "@/lib/platform";
import { statusMeta } from "@/lib/status";
import { EMPTY_GRAPH_NODES, useAgentGraph } from "@/stores/agentGraph";
import { useChat } from "@/stores/chat";
import { useLive } from "@/stores/live";
import { AgentsGraphView } from "./AgentsGraphView";
import { Composer } from "./Composer";
import { type ChatViewTab, ThreadHeader } from "./ThreadHeader";
import { PlanFollowUp } from "./PlanFollowUp";
import { shouldShowPlanFollowUp } from "./planFollowUpGuard";
import { Timeline } from "./Timeline";
import { TimelineSkeleton } from "./TimelineSkeleton";
import { useStickToBottom } from "./useStickToBottom";
import { AgentCursor } from "./AgentCursor";
import { selectAnyRevealing, useReveal } from "@/stores/reveal";
import { WorkingIndicator } from "./WorkingIndicator";
import "./chat.css";
import { t } from "@/i18n";

const EMPTY_ITEMS: ChatItem[] = [];
/** Window within which a second Escape press confirms stopping the running agent. */
const STOP_CONFIRM_MS = 600;

export function ChatView({
  threadId,
  onBack,
  viewTab: controlledViewTab,
  onViewTabChange,
}: {
  threadId: string;
  onBack?: () => void;
  viewTab?: ChatViewTab;
  onViewTabChange?: (tab: ChatViewTab) => void;
}) {
  const thread = useChat((s) => s.threads[threadId]);
  const threadStatus = useLive((s) => s.threads[threadId]?.status ?? "idle");
  const active = statusMeta(threadStatus).active;
  const projectId = useLive((s) => s.threads[threadId]?.projectId ?? null);
  const agent = useLive((s) => s.threads[threadId]?.agent ?? "claude_code");
  const planMode = useLive((s) => s.threads[threadId]?.permissionMode === "plan");
  const isLocalThread = !IS_PHONE_APP && deviceOfThread(threadId) === null;
  const revealing = useReveal(selectAnyRevealing);
  const subagentCount = useAgentGraph((s) => s.threads[threadId]?.nodes.length ?? 0);
  const runningSubagents = useAgentGraph((s) =>
    (s.threads[threadId]?.nodes ?? EMPTY_GRAPH_NODES).reduce((n, sub) => n + (sub.status === "running" ? 1 : 0), 0),
  );
  const [uncontrolledViewTab, setUncontrolledViewTab] = useState<ChatViewTab>("chat");
  const isControlledTab = controlledViewTab !== undefined;
  const viewTab = isControlledTab ? controlledViewTab : uncontrolledViewTab;
  const setViewTab = useCallback(
    (next: ChatViewTab) => {
      if (!isControlledTab) setUncontrolledViewTab(next);
      onViewTabChange?.(next);
    },
    [isControlledTab, onViewTabChange],
  );

  const scrollRoot = useScrollRoot();
  const contentRef = useRef<HTMLDivElement>(null);
  const [contentEl, setContentEl] = useState<HTMLDivElement | null>(null);
  const setContentRef = useCallback((el: HTMLDivElement | null) => {
    contentRef.current = el;
    setContentEl(el);
  }, []);
  const showAgents = viewTab === "agents" && subagentCount > 0;
  const { showPill, scrollToBottom } = useStickToBottom(scrollRoot, contentEl, showAgents);

  useEffect(() => {
    void useChat.getState().load(threadId);
    void useAgentGraph.getState().load(threadId);
    setViewTab("chat");
  }, [threadId, setViewTab]);

  useEffect(() => {
    if (subagentCount === 0 && viewTab === "agents") setViewTab("chat");
  }, [subagentCount, viewTab, setViewTab]);

  const [confirmStop, setConfirmStop] = useState(false);
  const stopTimerRef = useRef<number | null>(null);
  const stopArmedUntilRef = useRef(0);

  const clearStopConfirm = useCallback(() => {
    stopArmedUntilRef.current = 0;
    if (stopTimerRef.current !== null) {
      window.clearTimeout(stopTimerRef.current);
      stopTimerRef.current = null;
    }
    setConfirmStop(false);
  }, []);

  useEffect(() => {
    if (!active) clearStopConfirm();
  }, [active, clearStopConfirm]);

  useEffect(() => clearStopConfirm, [clearStopConfirm]);

  // Double-Échap stops the running agent — never while typing in a non-empty composer, in a single-line input
  // (chat rename), or while a dialog/menu/popover is open (they own Échap).
  useHotkey(
    "escape",
    (e) => {
      if (e.repeat || e.isComposing) return;
      const target = e.target as HTMLElement | null;
      if (target?.tagName === "INPUT") return;
      if (
        target instanceof HTMLTextAreaElement &&
        target.hasAttribute("data-composer") &&
        target.value.trim().length > 0
      ) {
        return;
      }
      if (document.querySelector(`${DISMISSIBLE_OVERLAY_SELECTOR}, #slash-menu-listbox`)) {
        return;
      }
      const now = performance.now();
      if (now <= stopArmedUntilRef.current) {
        clearStopConfirm();
        void useChat.getState().stop(threadId);
        return;
      }
      stopArmedUntilRef.current = now + STOP_CONFIRM_MS;
      setConfirmStop(true);
      if (stopTimerRef.current !== null) window.clearTimeout(stopTimerRef.current);
      stopTimerRef.current = window.setTimeout(() => {
        stopTimerRef.current = null;
        stopArmedUntilRef.current = 0;
        setConfirmStop(false);
      }, STOP_CONFIRM_MS);
    },
    { enabled: active, allowInInputs: true },
  );

  const loaded = thread?.loaded ?? false;
  const loading = thread?.loading ?? false;
  const error = thread?.error ?? null;
  const items = thread?.items ?? EMPTY_ITEMS;
  const last = items[items.length - 1];
  // "Working" while the agent is busy and nothing is streaming / waiting on the user.
  const working =
    active &&
    !(last && (last.kind === "text" || last.kind === "thinking") && last.streaming) &&
    !(last && last.kind === "permission" && last.state === "pending");

  useEffect(() => {
    if (loaded) {
      scrollToBottom(false);
    }
  }, [threadId, loaded, scrollToBottom]);

  const handleSent = useCallback(() => {
    scrollToBottom(true);
  }, [scrollToBottom]);

  const handlePillClick = useCallback(() => {
    scrollToBottom(true);
  }, [scrollToBottom]);

  return (
    <div className="flex min-h-full min-w-0 flex-col gap-4 px-4 md:px-6">
      {/* No bottom padding on this root: the sticky composer carries its own. Otherwise it shifts by that
          amount between "scrolled up" (pinned to the edge) and "at the bottom" (resting above the padding). */}
      <ThreadHeader
        threadId={threadId}
        viewTab={viewTab}
        onViewTabChange={setViewTab}
        subagentCount={subagentCount}
        runningSubagents={runningSubagents}
        onBack={onBack}
      />

      {showAgents && (
        <div className="mx-auto flex w-full min-w-0 max-w-3xl flex-1 flex-col">
          <AgentsGraphView threadId={threadId} agent={agent} />
        </div>
      )}
      {/* Hidden, not unmounted, under the Agents tab: rebuilt on return, it was laid out from estimated heights for a
          few frames (a visible bounce) and lost its scroll position and open blocks. */}
      <div
        ref={setContentRef}
        hidden={showAgents}
        className={cn(
          "relative mx-auto flex w-full min-w-0 max-w-3xl flex-col gap-4 sm:pl-10",
          // As tall as the conversation, not as the window: any block that grows resizes the column, which the
          // agent cursor and the stick-to-bottom follow.
          loaded && items.length > 0 ? "mb-auto" : "flex-1",
        )}
      >
        {!loaded && (loading || thread === undefined) ? (
          <TimelineSkeleton />
        ) : !loaded && error ? (
          <Alert variant="destructive" className="p-4">
            <XCircle />
            <AlertTitle>{t("chat.historyLoadError")}</AlertTitle>
            <AlertDescription className="col-start-2 select-text whitespace-pre-wrap break-words">
              {error}
            </AlertDescription>
            <div className="col-start-2 mt-3">
              <Button
                variant="outline"
                size="sm"
                className="text-foreground"
                onClick={() => void useChat.getState().load(threadId, true)}
              >
                {t("common.retry")}
              </Button>
            </div>
          </Alert>
        ) : loaded && items.length === 0 ? (
          <div className="my-auto flex flex-col items-center justify-center py-12 text-center">
            <AgentLogo agent={agent} size={32} className="text-muted-foreground" />
            <h2 className="mt-3 text-base font-semibold text-foreground">{t("chat.emptyTitle")}</h2>
            <p className="mt-1 text-sm text-muted-foreground">
              {t("chat.emptyHint")}
            </p>
          </div>
        ) : (
          <Timeline items={items} threadId={threadId} agent={agent} active={active} hidden={showAgents} />
        )}
        {loaded && working && <WorkingIndicator threadId={threadId} />}
        {/* Codex / Antigravity: no plan approval of their own, offer to run the plan only after a completed Plan turn. */}
        {shouldShowPlanFollowUp({ loaded, planMode, active, threadStatus, agent, lastItem: last }) && (
          <PlanFollowUp threadId={threadId} />
        )}
        {/* Absolutely positioned in the column gutter; it skips itself when measuring the last element. */}
        {loaded && <AgentCursor containerRef={contentRef} agent={agent} visible={!showAgents && (active || revealing)} />}
      </div>

      {/* The last error card already offers the fix; never show local CLI access notices for remote/mobile chats. */}
      {isLocalThread && !(last?.kind === "error" && last.issue !== null) && (
        <AgentAccessNotice agent={agent} timelineGutter />
      )}

      <Composer
        threadId={threadId}
        projectId={projectId}
        active={active}
        onSent={handleSent}
        showPill={showPill && !showAgents}
        onPillClick={handlePillClick}
        timelineGutter
        stopConfirm={confirmStop}
      />
    </div>
  );
}
