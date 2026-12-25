import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChevronUp } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ChatItem } from "@/bindings/ChatItem";
import { useScrollRoot } from "@/components/shell/ScrollRoot";
import { Button } from "@/components/ui/button";
import { AssistantText } from "./AssistantText";
import { BackgroundTaskLine } from "./BackgroundTaskLine";
import { CommandOutput } from "./CommandOutput";
import { ErrorItem } from "./ErrorItem";
import { FileEditBlock } from "./FileEditBlock";
import { PermissionCard } from "./PermissionCard";
import { PlanApproval } from "./PlanApproval";
import { PlanBlock } from "./PlanBlock";
import { QuestionCard } from "./QuestionCard";
import { QuestionSummary } from "./QuestionSummary";
import { TaskNotificationLine } from "./TaskNotificationLine";
import { TaskPlanCard } from "./TaskPlanCard";
import { EMPTY_PLAN } from "./taskPlanUtils";
import { ThinkingBlock } from "./ThinkingBlock";
import { ToolBlock } from "./ToolBlock";
import { baseToolName, isPlanToolName } from "./toolMeta";
import { MarkdownFileCard } from "./MarkdownFileCard";
import { baseName, documentText, isDocument, isPlanName } from "./planDocs";
import {
  TIMELINE_WINDOW_INITIAL,
  TIMELINE_WINDOW_STEP,
  computeDefaultOpenDiffIds,
  computeWindowStart,
} from "./timelineWindow";
import { TurnMarker } from "./TurnMarker";
import { UserMessage } from "./UserMessage";
import { GroupNotice } from "./group/GroupNotice";
import { GroupPost } from "./group/GroupPost";
import { useLive } from "@/stores/live";
import { t } from "@/i18n";

type ToolItem = Extract<ChatItem, { kind: "tool" }>;

/** Claude edits whose input carries the change (chats from before the diffs were stored). */
const INPUT_DIFF_TOOLS = new Set(["Edit", "MultiEdit", "Write"]);
/** Upward scroll distance from the top of the scroller that automatically prepends earlier items. */
const PREPEND_TRIGGER_PX = 360;

/** File modifications are shown as code blocks in the conversation; other tools as collapsed rows. */
function ToolItemView({
  item,
  expandSeq,
  defaultOpenDiff,
  fresh,
}: {
  item: ToolItem;
  expandSeq: number;
  defaultOpenDiff: boolean;
  fresh: boolean;
}) {
  if (baseToolName(item.name) === "ExitPlanMode") return <PlanBlock item={item} />;
  if (baseToolName(item.name) === "AskUserQuestion") return <QuestionSummary item={item} />;
  // Claude's own plan file (Plan mode) duplicates the plan block: keep it as a collapsed row.
  const planFile = item.changes.some((c) => c.path.includes("/.claude/plans/"));
  if (item.status === "ok" && item.changes.length > 0 && !planFile) {
    return (
      <div className="flex flex-col gap-2">
        {item.changes.map((change) => {
          // Plans and Antigravity artifacts: the Markdown document itself, not its diff.
          const doc = isDocument(change) ? documentText(change) : null;
          return doc !== null ? (
            <MarkdownFileCard
              key={change.path}
              name={baseName(change.path)}
              path={change.path}
              content={doc}
              badge={isPlanName(change.path) ? t("chat.planBadge") : undefined}
              note={change.kind === "update" ? t("chat.updated") : undefined}
            />
          ) : (
            <FileEditBlock key={change.path} change={change} defaultOpen={defaultOpenDiff} fresh={fresh} />
          );
        })}
      </div>
    );
  }
  const inputDiff = item.status === "ok" && defaultOpenDiff && INPUT_DIFF_TOOLS.has(baseToolName(item.name));
  return <ToolBlock item={item} defaultOpen={inputDiff} expandSeq={expandSeq} fresh={fresh} />;
}

const TimelineItem = memo(function TimelineItem({
  item,
  threadId,
  fresh,
  agent,
  isLastUser,
  canResend,
  expandSeq,
  defaultOpenDiff,
  planActive,
  isLatestPlan,
}: {
  item: ChatItem;
  threadId: string;
  fresh: boolean;
  agent: AgentKind;
  isLastUser: boolean;
  canResend: boolean;
  expandSeq: number;
  defaultOpenDiff: boolean;
  planActive: boolean;
  isLatestPlan: boolean;
}) {
  switch (item.kind) {
    case "user":
      return <UserMessage item={item} threadId={threadId} isLastUser={isLastUser} />;
    case "text":
      return <AssistantText item={item} fresh={fresh} threadId={threadId} />;
    case "thinking":
      return <ThinkingBlock item={item} />;
    case "tool":
      return (
        <ToolItemView
          item={item}
          expandSeq={expandSeq}
          defaultOpenDiff={defaultOpenDiff}
          fresh={fresh}
        />
      );
    case "permission":
      return item.toolName === "ExitPlanMode" ? (
        <PlanApproval item={item} threadId={threadId} />
      ) : item.toolName === "AskUserQuestion" ? (
        <QuestionCard item={item} threadId={threadId} />
      ) : (
        <PermissionCard item={item} threadId={threadId} />
      );
    case "error":
      return <ErrorItem item={item} agent={agent} threadId={threadId} canResend={canResend} />;
    case "command":
      return <CommandOutput item={item} />;
    case "turn":
      return <TurnMarker item={item} agent={agent} />;
    case "group_post":
      return <GroupPost item={item} threadId={threadId} fresh={fresh} />;
    case "group_notice":
      return <GroupNotice item={item} threadId={threadId} />;
    case "task_notification":
      return <TaskNotificationLine item={item} />;
    case "task_plan":
      return (
        <TaskPlanCard
          threadId={threadId}
          planId={item.id}
          tasks={item.tasks}
          active={planActive}
          isLatest={isLatestPlan}
        />
      );
  }
});

/** Entrance per kind: messages rise, tools/cards slide, markers fade. */
const ENTER: Record<ChatItem["kind"], string> = {
  user: "animate-in fade-in-0 slide-in-from-bottom-2 duration-300",
  text: "",
  thinking: "animate-in fade-in-0 duration-300",
  tool: "",
  permission: "animate-in fade-in-0 slide-in-from-bottom-2 zoom-in-[0.98] duration-300",
  error: "animate-in fade-in-0 slide-in-from-bottom-1 duration-300",
  command: "animate-in fade-in-0 slide-in-from-bottom-1 duration-300",
  turn: "animate-in fade-in-0 duration-500",
  task_notification: "animate-in fade-in-0 duration-300",
  task_plan: "",
  group_post: "animate-in fade-in-0 slide-in-from-bottom-2 duration-300",
  group_notice: "animate-in fade-in-0 duration-300",
};

/**
 * Room for the copy / edit row inside the wrapper's box, taken back by the negative margin: settled items clip what
 * overflows them (`content-visibility`). An answer's row fits in the gap below it.
 */
const ACTIONS_ROOM: Partial<Record<ChatItem["kind"], string>> = { text: "pb-4 -mb-4", user: "pb-2 -mb-2" };

/** One-line rows (tools, answered permissions): consecutive ones sit closer together, as a group. */
function isRow(item: ChatItem | null): boolean {
  return item !== null && (item.kind === "tool" || (item.kind === "permission" && item.state !== "pending"));
}

function isSettledItem(item: ChatItem, fresh: boolean): boolean {
  if (fresh) return false;
  if ((item.kind === "text" || item.kind === "thinking") && item.streaming) return false;
  if (item.kind === "permission" && item.state === "pending") return false;
  if (item.kind === "tool" && (item.status === "running" || item.status === "background")) return false;
  return true;
}

export const Timeline = memo(function Timeline({
  items,
  threadId,
  agent,
  active,
  hidden = false,
  embedded = false,
}: {
  items: ChatItem[];
  threadId: string;
  agent: AgentKind;
  active: boolean;
  /** Another view covers the conversation (Agents tab). */
  hidden?: boolean;
  /** Part of a participant's work, shown inside a group chat: no plan card, no loading while scrolling. */
  embedded?: boolean;
}) {
  // Items present at first render (history) don't animate; only what arrives afterwards does.
  const initial = useRef<Set<string> | null>(null);
  if (initial.current === null) initial.current = new Set(items.map((i) => i.id));
  const seen = initial.current;
  // Shown again, an element replays its CSS entrance: nothing that arrived before the return may still have one.
  // Those have no known height yet: laid out in full (not « settled »), else the return shifts by the estimate.
  const arrivedHidden = useRef(new Set<string>()).current;
  if (hidden) {
    for (const it of items) {
      if (seen.has(it.id)) continue;
      seen.add(it.id);
      arrivedHidden.add(it.id);
    }
  }

  const scrollRoot = useScrollRoot();
  // Keep `windowStart` anchored as new live items append so neither streaming nor reading history jumps.
  const [windowStart, setWindowStart] = useState(() => computeWindowStart(items, TIMELINE_WINDOW_INITIAL));
  const initializedWindowRef = useRef(items.length > 0);
  if (!initializedWindowRef.current && items.length > 0) {
    initializedWindowRef.current = true;
    const start = computeWindowStart(items, TIMELINE_WINDOW_INITIAL);
    if (start !== windowStart) setWindowStart(start);
  }
  const effectiveStart = Math.min(windowStart, items.length);
  const prependAnchorRef = useRef<{ prevHeight: number; prevTop: number } | null>(null);
  const pendingJumpRef = useRef<string | null>(null);

  const taskPlan = useLive((s) => (embedded ? EMPTY_PLAN : (s.threads[threadId]?.taskPlan ?? EMPTY_PLAN)));

  // Single O(N) pass over `items` (memoized by array ref) instead of four separate scans per render.
  const meta = useMemo(() => {
    let hasPlanItems = false;
    let latestPlanItemId: string | null = null;
    let firstPlanToolIdx = -1;
    let lastUserId: string | null = null;
    const backgroundTools: ToolItem[] = [];

    for (let i = 0; i < items.length; i++) {
      const it = items[i]!;
      if (it.kind === "user") {
        lastUserId = it.id;
      } else if (it.kind === "task_plan") {
        hasPlanItems = true;
        latestPlanItemId = it.id;
      } else if (it.kind === "tool") {
        if (firstPlanToolIdx === -1 && isPlanToolName(it.name)) {
          firstPlanToolIdx = i;
        }
        if (it.status === "background") {
          backgroundTools.push(it);
        }
      }
    }
    return {
      hasPlanItems,
      latestPlanItemId,
      firstPlanToolIdx: hasPlanItems ? -1 : firstPlanToolIdx,
      lastUserId,
      backgroundTools,
      defaultOpenDiffs: computeDefaultOpenDiffIds(items),
    };
  }, [items]);

  const hiddenCount = effectiveStart;
  const visibleItems = useMemo(
    () => (effectiveStart === 0 ? items : items.slice(effectiveStart)),
    [items, effectiveStart],
  );

  const expandWindow = useCallback(
    (step = TIMELINE_WINDOW_STEP) => {
      if (effectiveStart <= 0) return;
      if (scrollRoot) {
        prependAnchorRef.current = { prevHeight: scrollRoot.scrollHeight, prevTop: scrollRoot.scrollTop };
        scrollRoot.dataset.timelinePrepending = "1";
      }
      setWindowStart((prev) => {
        const clamped = Math.min(prev, items.length);
        const targetVisible = items.length - clamped + step;
        const next = computeWindowStart(items, targetVisible);
        return Math.min(next, Math.max(0, clamped - 1));
      });
    },
    [effectiveStart, items, scrollRoot],
  );

  // Preserve scroll position seamlessly when earlier items are prepended above the viewport.
  useLayoutEffect(() => {
    const anchor = prependAnchorRef.current;
    if (!anchor || !scrollRoot) return;
    prependAnchorRef.current = null;
    const delta = scrollRoot.scrollHeight - anchor.prevHeight;
    if (delta > 0) {
      scrollRoot.scrollTop = anchor.prevTop + delta;
    }
    const raf = requestAnimationFrame(() => {
      delete scrollRoot.dataset.timelinePrepending;
    });
    return () => cancelAnimationFrame(raf);
  }, [effectiveStart, scrollRoot]);

  // Auto-prepend earlier turns when the user scrolls upward near the top of the scroller.
  useEffect(() => {
    if (embedded || !scrollRoot || hiddenCount === 0) return;
    let lastTop = scrollRoot.scrollTop;
    let armed = lastTop > PREPEND_TRIGGER_PX;
    let pending = false;
    const onScroll = () => {
      const top = scrollRoot.scrollTop;
      if (top > PREPEND_TRIGGER_PX) {
        armed = true;
      } else if (armed && !pending && top < lastTop - 1 && top < PREPEND_TRIGGER_PX) {
        pending = true;
        expandWindow();
      }
      lastTop = top;
    };
    scrollRoot.addEventListener("scroll", onScroll, { passive: true });
    return () => scrollRoot.removeEventListener("scroll", onScroll);
  }, [embedded, scrollRoot, hiddenCount, expandWindow]);

  const foldPlanTools = meta.hasPlanItems || taskPlan.length > 0 || active;
  const hasUser = meta.lastUserId !== null;

  const [expandedTool, setExpandedTool] = useState<{ id: string; seq: number } | null>(null);
  const handleJumpToTool = useCallback(
    (toolId: string) => {
      const targetEl = document.getElementById(`tool-item-${toolId}`);
      if (targetEl) {
        targetEl.scrollIntoView({ behavior: "auto", block: "center" });
        setExpandedTool((prev) => ({ id: toolId, seq: (prev?.seq ?? 0) + 1 }));
        return;
      }
      const idx = items.findIndex((it) => it.id === toolId);
      if (idx >= 0 && idx < effectiveStart) {
        pendingJumpRef.current = toolId;
        setWindowStart(computeWindowStart(items, items.length - idx + TIMELINE_WINDOW_STEP));
        setExpandedTool((prev) => ({ id: toolId, seq: (prev?.seq ?? 0) + 1 }));
      }
    },
    [items, effectiveStart],
  );

  useEffect(() => {
    const jumpId = pendingJumpRef.current;
    if (!jumpId) return;
    const el = document.getElementById(`tool-item-${jumpId}`);
    if (!el) return;
    pendingJumpRef.current = null;
    el.scrollIntoView({ behavior: "auto", block: "center" });
  }, [effectiveStart]);

  let previous: ChatItem | null = null;

  return (
    <>
      {hiddenCount > 0 && (
        <div data-cursor-skip className="flex justify-center pt-1">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => expandWindow()}
            className="h-7 gap-1.5 rounded-full text-xs text-muted-foreground hover:text-foreground"
          >
            <ChevronUp className="size-3.5" aria-hidden />
            {t("chat.showEarlierItems", { n: hiddenCount })}
          </Button>
        </div>
      )}
      {visibleItems.map((item, offset) => {
        const idx = effectiveStart + offset;
        if (item.kind === "tool" && isPlanToolName(item.name) && foldPlanTools) {
          if (!meta.hasPlanItems && idx === meta.firstPlanToolIdx && taskPlan.length > 0) {
            return (
              <div key="task-plan-card" className="min-w-0">
                <TaskPlanCard threadId={threadId} tasks={taskPlan} active={active} isLatest />
              </div>
            );
          }
          return null;
        }
        const fresh = !seen.has(item.id);
        const settled = isSettledItem(item, fresh || arrivedHidden.has(item.id));
        const grouped = isRow(item) && isRow(previous);
        previous = item;
        return (
          <div
            key={item.id}
            id={item.kind === "tool" ? `tool-item-${item.id}` : undefined}
            className={cn(
              // An item with nothing to show must not leave a double gap.
              "min-w-0 empty:hidden",
              ACTIONS_ROOM[item.kind],
              grouped && "-mt-2",
              item.kind === "tool" && "scroll-mt-24",
              settled && "timeline-item-settled",
              fresh && ENTER[item.kind],
            )}
          >
            <TimelineItem
              item={item}
              threadId={threadId}
              fresh={fresh}
              agent={agent}
              isLastUser={item.kind === "user" && item.id === meta.lastUserId}
              canResend={item.kind === "error" && hasUser}
              expandSeq={item.kind === "tool" && expandedTool?.id === item.id ? expandedTool.seq : 0}
              defaultOpenDiff={fresh || meta.defaultOpenDiffs.has(item.id)}
              planActive={active && item.kind === "task_plan" && item.id === meta.latestPlanItemId}
              isLatestPlan={item.kind === "task_plan" && item.id === meta.latestPlanItemId}
            />
          </div>
        );
      })}
      {!meta.hasPlanItems && taskPlan.length > 0 && meta.firstPlanToolIdx === -1 && (
        <div key="task-plan-card" className="min-w-0">
          <TaskPlanCard threadId={threadId} tasks={taskPlan} active={active} isLatest />
        </div>
      )}
      {meta.backgroundTools.length > 0 && (
        <div data-cursor-skip className="flex min-w-0 flex-col gap-1">
          {meta.backgroundTools.map((tool) => (
            <BackgroundTaskLine
              key={tool.id}
              item={tool}
              fresh={!seen.has(tool.id)}
              onJump={handleJumpToTool}
            />
          ))}
        </div>
      )}
    </>
  );
});
