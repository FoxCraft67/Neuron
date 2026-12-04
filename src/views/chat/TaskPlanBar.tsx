import { memo } from "react";
import { LiveTimer } from "@/components/ui/LiveTimer";
import { t } from "@/i18n";
import { useLive } from "@/stores/live";
import { activePlanStep, EMPTY_PLAN, stepLabel } from "./taskPlanUtils";

/**
 * Compact sticky progress strip above the composer while the chat is working on a task plan:
 * « Étape 2/3 · Writing b.txt · 0:12 ».
 */
export const TaskPlanBar = memo(function TaskPlanBar({
  threadId,
  active,
}: {
  threadId: string | null;
  active: boolean;
}) {
  const tasks = useLive((s) => (threadId ? (s.threads[threadId]?.taskPlan ?? EMPTY_PLAN) : EMPTY_PLAN));
  if (!active || !threadId || tasks.length === 0) return null;

  const current = activePlanStep(tasks);
  if (!current) return null;

  const { task, index } = current;
  const label = stepLabel(task);
  const showTimer = task.status === "in_progress" && task.startedAt != null && task.endedAt == null;

  const scrollToPlan = () => {
    document.getElementById(`task-plan-${threadId}`)?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  };

  return (
    <button
      type="button"
      onClick={scrollToPlan}
      title={t("chat.taskPlanJump")}
      aria-live="polite"
      className="mb-1.5 flex w-full min-w-0 cursor-pointer items-center gap-2 rounded-lg border bg-card px-3 py-1.5 text-left text-xs text-muted-foreground outline-none transition-colors duration-150 hover:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring/50 animate-in fade-in-0 slide-in-from-bottom-1"
    >
      <span className="size-1.5 shrink-0 rounded-full bg-live animate-pulse" aria-hidden />
      <span className="shrink-0 font-medium text-foreground">
        {t("chat.taskPlanStep", { current: index + 1, total: tasks.length })}
      </span>
      <span aria-hidden className="shrink-0 text-muted-foreground/60">
        ·
      </span>
      <span className="min-w-0 flex-1 truncate text-foreground/90">{label}</span>
      {showTimer && task.startedAt != null && (
        <>
          <span aria-hidden className="shrink-0 text-muted-foreground/60">
            ·
          </span>
          <LiveTimer startedAt={task.startedAt} className="shrink-0 text-xs text-live" />
        </>
      )}
    </button>
  );
});
