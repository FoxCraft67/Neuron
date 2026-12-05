import { memo, useCallback, useMemo, useRef, useState } from "react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ChatItem } from "@/bindings/ChatItem";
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
import { TurnMarker } from "./TurnMarker";
import { UserMessage } from "./UserMessage";
import { useLive } from "@/stores/live";
import { t } from "@/i18n";

type ToolItem = Extract<ChatItem, { kind: "tool" }>;

/** Claude edits whose input carries the change (chats from before the diffs were stored). */
const INPUT_DIFF_TOOLS = new Set(["Edit", "MultiEdit", "Write"]);

/** File modifications are shown as code blocks in the conversation; other tools as collapsed rows. */
function ToolItemView({ item, expandSeq }: { item: ToolItem; expandSeq: number }) {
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
            <FileEditBlock key={change.path} change={change} />
          );
        })}
      </div>
    );
  }
  const inputDiff = item.status === "ok" && INPUT_DIFF_TOOLS.has(baseToolName(item.name));
  return <ToolBlock item={item} defaultOpen={inputDiff} expandSeq={expandSeq} />;
}

const TimelineItem = memo(function TimelineItem({
  item,
  threadId,
  fresh,
  agent,
  isLastUser,
  canResend,
  expandSeq,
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
      return <ToolItemView item={item} expandSeq={expandSeq} />;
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
    case "task_notification":
      return <TaskNotificationLine item={item} />;
    case "task_plan":
      return <TaskPlanCard threadId={threadId} planId={item.id} tasks={item.tasks} active={planActive} isLatest={isLatestPlan} />;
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
};

export const Timeline = memo(function Timeline({
  items,
  threadId,
  agent,
  active,
}: {
  items: ChatItem[];
  threadId: string;
  agent: AgentKind;
  active: boolean;
}) {
  // Items present at first render (history) don't animate; only what arrives afterwards does.
  const initial = useRef<Set<string> | null>(null);
  if (initial.current === null) initial.current = new Set(items.map((i) => i.id));
  const seen = initial.current;

  const taskPlan = useLive((s) => s.threads[threadId]?.taskPlan ?? EMPTY_PLAN);
  let hasPlanItems = false;
  let latestPlanItemId: string | null = null;
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it?.kind === "task_plan") {
      hasPlanItems = true;
      latestPlanItemId = it.id;
      break;
    }
  }
  const firstPlanToolIdx = hasPlanItems ? -1 : items.findIndex((i) => i.kind === "tool" && isPlanToolName(i.name));
  const foldPlanTools = hasPlanItems || taskPlan.length > 0 || active;

  const backgroundTools = useMemo(
    () => items.filter((item): item is ToolItem => item.kind === "tool" && item.status === "background"),
    [items],
  );
  const [expandedTool, setExpandedTool] = useState<{ id: string; seq: number } | null>(null);
  const handleJumpToTool = useCallback((toolId: string) => {
    document.getElementById(`tool-item-${toolId}`)?.scrollIntoView({ behavior: "auto", block: "center" });
    setExpandedTool((prev) => ({ id: toolId, seq: (prev?.seq ?? 0) + 1 }));
  }, []);

  let lastUserId: string | null = null;
  for (let i = items.length - 1; i >= 0; i--) {
    if (items[i]?.kind === "user") {
      lastUserId = items[i]!.id;
      break;
    }
  }
  const hasUser = lastUserId !== null;

  return (
    <>
      {items.map((item, idx) => {
        if (item.kind === "tool" && isPlanToolName(item.name) && foldPlanTools) {
          if (!hasPlanItems && idx === firstPlanToolIdx && taskPlan.length > 0) {
            return (
              <div key="task-plan-card" className="min-w-0">
                <TaskPlanCard threadId={threadId} tasks={taskPlan} active={active} isLatest />
              </div>
            );
          }
          return null;
        }
        return (
          <div
            key={item.id}
            id={item.kind === "tool" ? `tool-item-${item.id}` : undefined}
            className={cn(
              "min-w-0",
              item.kind === "tool" && "scroll-mt-24",
              !seen.has(item.id) && ENTER[item.kind],
            )}
          >
            <TimelineItem
              item={item}
              threadId={threadId}
              fresh={!seen.has(item.id)}
              agent={agent}
              isLastUser={item.kind === "user" && item.id === lastUserId}
              canResend={item.kind === "error" && hasUser}
              expandSeq={item.kind === "tool" && expandedTool?.id === item.id ? expandedTool.seq : 0}
              planActive={active && item.kind === "task_plan" && item.id === latestPlanItemId}
              isLatestPlan={item.kind === "task_plan" && item.id === latestPlanItemId}
            />
          </div>
        );
      })}
      {!hasPlanItems && taskPlan.length > 0 && firstPlanToolIdx === -1 && (
        <div key="task-plan-card" className="min-w-0">
          <TaskPlanCard threadId={threadId} tasks={taskPlan} active={active} isLatest />
        </div>
      )}
      {backgroundTools.length > 0 && (
        <div data-cursor-skip className="flex min-w-0 flex-col gap-1">
          {backgroundTools.map((tool) => (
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
