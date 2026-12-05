import { memo, useState } from "react";
import { CheckCircle2, ChevronRight, Circle, CircleDot, ListChecks, XCircle } from "lucide-react";
import { cn } from "cn";
import type { PlanTask } from "@/bindings/PlanTask";
import type { PlanTaskStatus } from "@/bindings/PlanTaskStatus";
import { Badge } from "@/components/ui/badge";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { useNow } from "@/hooks/useNow";
import { type MessageKey, t } from "@/i18n";
import { formatElapsed } from "@/lib/format";
import { useLive } from "@/stores/live";
import { activePlanStep, computePlanTotalMs, hasLiveStepTimer, stepLabel } from "./taskPlanUtils";

const STATUS_ARIA: Record<PlanTaskStatus, MessageKey> = {
  pending: "chat.taskStatusPending",
  in_progress: "chat.taskStatusInProgress",
  completed: "chat.taskStatusCompleted",
  cancelled: "chat.taskStatusCancelled",
};

function StepIcon({ status, active }: { status: PlanTaskStatus; active: boolean }) {
  const label = t(STATUS_ARIA[status]);
  switch (status) {
    case "completed":
      return <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-ok" aria-label={label} />;
    case "in_progress":
      return (
        <CircleDot
          className={cn("mt-0.5 size-4 shrink-0 text-live", active && "chat-pulse")}
          aria-label={label}
        />
      );
    case "cancelled":
      return <XCircle className="mt-0.5 size-4 shrink-0 text-muted-foreground/60" aria-label={label} />;
    case "pending":
      return <Circle className="mt-0.5 size-4 shrink-0 text-muted-foreground/50" aria-label={label} />;
  }
}

/** Leaf component so the 1 s clock only re-renders the total counter while a step is actively running. */
function RunningTotalTimer({
  tasks,
  fallbackEnd,
}: {
  tasks: PlanTask[];
  fallbackEnd: number | null;
}) {
  const now = useNow(1000);
  const total = computePlanTotalMs(tasks, now, true, fallbackEnd);
  if (total === null) return null;
  return (
    <span
      className="inline-flex shrink-0 items-center gap-1 font-mono text-xs tabular-nums text-muted-foreground"
      title={t("chat.taskPlanTotal")}
    >
      <span className="hidden font-sans sm:inline">{t("chat.taskPlanTotal")}</span>
      <span>{formatElapsed(total)}</span>
    </span>
  );
}

function PlanTotalTimer({
  tasks,
  active,
  fallbackEnd,
}: {
  tasks: PlanTask[];
  active: boolean;
  fallbackEnd: number | null;
}) {
  if (hasLiveStepTimer(tasks, active)) {
    return <RunningTotalTimer tasks={tasks} fallbackEnd={fallbackEnd} />;
  }
  const total = computePlanTotalMs(tasks, 0, false, fallbackEnd);
  if (total === null) return null;
  return (
    <span
      className="inline-flex shrink-0 items-center gap-1 font-mono text-xs tabular-nums text-muted-foreground"
      title={t("chat.taskPlanTotal")}
    >
      <span className="hidden font-sans sm:inline">{t("chat.taskPlanTotal")}</span>
      <span>{formatElapsed(total)}</span>
    </span>
  );
}

/** Live step/task plan card rendered in place of the folded planning tool calls in the timeline. */
export const TaskPlanCard = memo(function TaskPlanCard({
  threadId,
  planId,
  tasks,
  active,
  isLatest = true,
}: {
  threadId: string;
  planId?: string;
  tasks: PlanTask[];
  active: boolean;
  isLatest?: boolean;
}) {
  const [open, setOpen] = useState(true);
  const fallbackEnd = useLive((s) => {
    const th = s.threads[threadId];
    return th ? (th.endedAt ?? th.updatedAt) : null;
  });
  const effectiveFallbackEnd = isLatest ? fallbackEnd : null;

  if (tasks.length === 0) return null;

  const totalCount = tasks.length;
  const doneCount = tasks.filter((task) => task.status === "completed").length;
  const effectiveTotal = tasks.filter((task) => task.status !== "cancelled").length;
  const allDone = effectiveTotal > 0 && doneCount === effectiveTotal;
  const hasInProgress = tasks.some((task) => task.status === "in_progress");
  const current = activePlanStep(tasks);
  const pct = effectiveTotal > 0 ? Math.min(100, Math.round((doneCount / effectiveTotal) * 100)) : 0;

  return (
    <div
      id={isLatest ? `task-plan-${threadId}` : `task-plan-${threadId}-${planId ?? "history"}`}
      className="overflow-hidden rounded-xl border bg-card animate-in fade-in-0 slide-in-from-bottom-2 duration-200"
    >
      <div className="flex min-w-0 items-center gap-2 px-3 py-2">
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open}
          className="flex min-w-0 flex-1 items-center gap-2 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <ChevronRight
            className={cn(
              "size-4 shrink-0 text-muted-foreground transition-transform duration-150",
              open && "rotate-90",
            )}
          />
          <ListChecks
            className={cn(
              "size-4 shrink-0",
              allDone ? "text-ok" : hasInProgress && active ? "text-live" : "text-muted-foreground",
            )}
          />
          <span className="shrink-0 text-xs font-medium text-foreground">{t("chat.taskPlanTitle")}</span>
          <Badge
            variant="secondary"
            className={cn("shrink-0 font-mono text-[11px] tabular-nums", allDone && "text-ok")}
          >
            {t("chat.taskPlanProgress", { done: doneCount, total: totalCount })}
          </Badge>
          {!open && current && (
            <span className="min-w-0 truncate text-xs text-muted-foreground">{stepLabel(current.task)}</span>
          )}
        </button>
        <PlanTotalTimer tasks={tasks} active={active} fallbackEnd={effectiveFallbackEnd} />
      </div>

      {totalCount > 0 && (
        <div className="h-0.5 w-full bg-muted" aria-hidden>
          <div
            className={cn(
              "h-full transition-[width,background-color] duration-150",
              allDone ? "bg-ok" : "bg-live",
            )}
            style={{ width: `${pct}%` }}
          />
        </div>
      )}

      {open && (
        <ol className="divide-y divide-border/50 px-3 py-1">
          {tasks.map((task) => {
            const activeText = task.activeLabel?.trim();
            const showActiveSub =
              task.status === "in_progress" && Boolean(activeText) && activeText !== task.title;
            const showLive = task.status === "in_progress" && task.startedAt != null && task.endedAt == null;
            const frozenEnd =
              task.endedAt ??
              (!active && effectiveFallbackEnd != null && task.startedAt != null && effectiveFallbackEnd >= task.startedAt
                ? effectiveFallbackEnd
                : null);

            return (
              <li key={task.id} className="flex min-w-0 items-start gap-2.5 py-2 text-sm">
                <StepIcon status={task.status} active={active} />
                <div className="min-w-0 flex-1">
                  <div
                    className={cn(
                      "break-words leading-5",
                      task.status === "in_progress" && "font-medium text-foreground",
                      task.status === "completed" && "text-muted-foreground",
                      task.status === "pending" && "text-foreground/85",
                      task.status === "cancelled" && "text-muted-foreground/70 line-through",
                    )}
                  >
                    {task.title}
                  </div>
                  {showActiveSub && <div className="mt-0.5 truncate text-xs text-live">{activeText}</div>}
                </div>
                {task.startedAt != null && (showLive && active ? (
                  <LiveTimer startedAt={task.startedAt} className="mt-0.5 shrink-0 text-xs text-live" />
                ) : frozenEnd != null ? (
                  <LiveTimer
                    startedAt={task.startedAt}
                    endedAt={frozenEnd}
                    className="mt-0.5 shrink-0 text-xs text-muted-foreground"
                  />
                ) : null)}
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
});
