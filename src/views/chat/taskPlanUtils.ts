import type { PlanTask } from "@/bindings/PlanTask";

/** Stable empty array for Zustand selectors (avoids allocating a fresh array on every render). */
export const EMPTY_PLAN: PlanTask[] = [];

/** Current step to highlight: the first in-progress step, else the first pending step, else null when finished. */
export function activePlanStep(tasks: PlanTask[]): { task: PlanTask; index: number } | null {
  const inProgress = tasks.findIndex((task) => task.status === "in_progress");
  if (inProgress >= 0) return { task: tasks[inProgress]!, index: inProgress };
  const pending = tasks.findIndex((task) => task.status === "pending");
  if (pending >= 0) return { task: tasks[pending]!, index: pending };
  return null;
}

/** Label shown for a step: uses `activeLabel` (e.g. "Writing a.txt") while in progress, else its title. */
export function stepLabel(task: PlanTask): string {
  if (task.status === "in_progress") {
    const active = task.activeLabel?.trim();
    if (active) return active;
  }
  return task.title;
}

/** True when at least one step has a live running timer while the chat is active. */
export function hasLiveStepTimer(tasks: PlanTask[], active: boolean): boolean {
  return active && tasks.some((t) => t.status === "in_progress" && t.startedAt != null && t.endedAt == null);
}

/** Sum of elapsed ms across steps that have started, or null if none have started yet. */
export function computePlanTotalMs(
  tasks: PlanTask[],
  now: number,
  active: boolean,
  fallbackEnd: number | null,
): number | null {
  let total = 0;
  let startedAny = false;
  for (const task of tasks) {
    if (task.startedAt == null) continue;
    startedAny = true;
    if (task.endedAt != null) {
      total += Math.max(0, task.endedAt - task.startedAt);
    } else if (task.status === "in_progress") {
      if (active) {
        total += Math.max(0, now - task.startedAt);
      } else if (fallbackEnd != null && fallbackEnd >= task.startedAt) {
        total += Math.max(0, fallbackEnd - task.startedAt);
      }
    }
  }
  return startedAny ? total : null;
}
