//! Live task plan state per chat: merges adapter plan updates and stamps start/end times on transitions.

use crate::agents::events::{PlanTask, PlanTaskStatus};

/// Draft step emitted by an adapter before Neuron assigns timestamps and merges it into the current plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanTaskDraft {
    /// Native task id (Claude Code `"1"`, `"2"`…). `None` when the CLI sends positional steps without ids
    /// (Antigravity `update_steps`, Codex `todo_list`), which are keyed by position + title.
    pub id: Option<String>,
    pub title: String,
    pub active_label: Option<String>,
    pub status: PlanTaskStatus,
}

/// Normalized plan mutation emitted by an agent parser and consumed by [`TaskPlanTracker`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskPlanOp {
    /// Claude Code `TaskCreate`: appends a new task (starts a fresh list if a completed plan restarts at `"1"`).
    Create { id: String, title: String, active_label: Option<String> },
    /// Claude Code `TaskUpdate` / `TaskGet`: updates fields and/or status of a task by id (creates if unknown).
    Update { id: String, title: Option<String>, active_label: Option<String>, status: Option<PlanTaskStatus> },
    /// Claude Code `TaskList`: resyncs the whole list from the CLI while preserving timestamps & active labels.
    SyncList(Vec<PlanTaskDraft>),
    /// Antigravity `update_steps` / Codex `todo_list`: replaces the whole list, matching previous steps by
    /// position + title (then title) so timestamps survive across updates.
    ReplaceList(Vec<PlanTaskDraft>),
}

/// Parses a status string from Claude Code (`pending` / `in_progress` / `completed` / `deleted` / `cancelled`)
/// or Antigravity (`pending` / `in_progress` / `done` / `skipped` / `failed`).
pub fn parse_status(raw: &str) -> Option<PlanTaskStatus> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pending" | "todo" | "not_started" => Some(PlanTaskStatus::Pending),
        "in_progress" | "in-progress" | "running" | "active" => Some(PlanTaskStatus::InProgress),
        "completed" | "done" => Some(PlanTaskStatus::Completed),
        "cancelled" | "canceled" | "deleted" | "skipped" | "failed" => Some(PlanTaskStatus::Cancelled),
        _ => None,
    }
}

/// Per-chat live plan tracker owned by [`crate::agents::registry::AgentRegistry`].
#[derive(Debug, Clone, Default)]
pub struct TaskPlanTracker {
    tasks: Vec<PlanTask>,
}

impl TaskPlanTracker {
    pub fn from_tasks(tasks: Vec<PlanTask>) -> Self {
        Self { tasks }
    }

    #[cfg(test)]
    pub fn tasks(&self) -> &[PlanTask] {
        &self.tasks
    }

    /// Applies `op` at timestamp `now` (Unix ms). Returns `Some(updated_list)` when the plan changed.
    pub fn apply(&mut self, op: TaskPlanOp, now: i64) -> Option<Vec<PlanTask>> {
        let before = self.tasks.clone();
        match op {
            TaskPlanOp::Create { id, title, active_label } => {
                let title = title.trim().to_string();
                if id.trim().is_empty() || title.is_empty() {
                    return None;
                }
                let active_label = clean_opt(active_label);
                // A resumed/subsequent session starting a brand-new plan reuses id "1" once the old plan ended.
                let all_finished = !self.tasks.is_empty()
                    && self
                        .tasks
                        .iter()
                        .all(|t| matches!(t.status, PlanTaskStatus::Completed | PlanTaskStatus::Cancelled));
                if all_finished && self.tasks.iter().any(|t| t.id == id) {
                    self.tasks.clear();
                }
                if let Some(existing) = self.tasks.iter_mut().find(|t| t.id == id) {
                    existing.title = title;
                    if active_label.is_some() {
                        existing.active_label = active_label;
                    }
                } else {
                    self.tasks.push(PlanTask {
                        id,
                        title,
                        active_label,
                        status: PlanTaskStatus::Pending,
                        started_at: None,
                        ended_at: None,
                    });
                }
            }
            TaskPlanOp::Update { id, title, active_label, status } => {
                if id.trim().is_empty() {
                    return None;
                }
                let title = clean_opt(title);
                let active_label = clean_opt(active_label);
                if let Some(existing) = self.tasks.iter_mut().find(|t| t.id == id) {
                    if let Some(t) = title {
                        existing.title = t;
                    }
                    if active_label.is_some() {
                        existing.active_label = active_label;
                    }
                    if let Some(next_status) = status {
                        transition(existing, next_status, now);
                    }
                } else if let Some(t) = title {
                    let st = status.unwrap_or(PlanTaskStatus::Pending);
                    self.tasks.push(new_task(id, t, active_label, st, now));
                }
            }
            TaskPlanOp::SyncList(drafts) => {
                if drafts.is_empty() {
                    return None;
                }
                let prev = std::mem::take(&mut self.tasks);
                let mut next = Vec::with_capacity(drafts.len());
                for (i, draft) in drafts.into_iter().enumerate() {
                    let title = draft.title.trim().to_string();
                    if title.is_empty() {
                        continue;
                    }
                    let id = draft.id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("{i}:{title}"));
                    let active_label = clean_opt(draft.active_label);
                    if let Some(old) = prev.iter().find(|t| t.id == id) {
                        let mut updated = old.clone();
                        updated.title = title;
                        if active_label.is_some() {
                            updated.active_label = active_label;
                        }
                        transition(&mut updated, draft.status, now);
                        next.push(updated);
                    } else {
                        next.push(new_task(id, title, active_label, draft.status, now));
                    }
                }
                self.tasks = next;
            }
            TaskPlanOp::ReplaceList(drafts) => {
                if drafts.is_empty() {
                    return None;
                }
                let prev = std::mem::take(&mut self.tasks);
                let mut matched = vec![false; prev.len()];
                let mut next = Vec::with_capacity(drafts.len());
                for (i, draft) in drafts.into_iter().enumerate() {
                    let title = draft.title.trim().to_string();
                    if title.is_empty() {
                        continue;
                    }
                    let id = draft.id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("{i}:{title}"));
                    let active_label = clean_opt(draft.active_label);
                    // Key by position + title first (exact id match), then fall back to first unmatched same title.
                    let prev_idx = prev
                        .iter()
                        .enumerate()
                        .find(|(idx, t)| !matched[*idx] && t.id == id)
                        .or_else(|| prev.iter().enumerate().find(|(idx, t)| !matched[*idx] && t.title == title))
                        .map(|(idx, _)| idx);
                    if let Some(idx) = prev_idx {
                        matched[idx] = true;
                        let mut updated = prev[idx].clone();
                        updated.id = id;
                        updated.title = title;
                        if active_label.is_some() {
                            updated.active_label = active_label;
                        }
                        transition(&mut updated, draft.status, now);
                        next.push(updated);
                    } else {
                        next.push(new_task(id, title, active_label, draft.status, now));
                    }
                }
                if next.is_empty() {
                    self.tasks = prev;
                    return None;
                }
                self.tasks = next;
            }
        }
        (self.tasks != before).then(|| self.tasks.clone())
    }
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn new_task(id: String, title: String, active_label: Option<String>, status: PlanTaskStatus, now: i64) -> PlanTask {
    let (started_at, ended_at) = match status {
        PlanTaskStatus::Pending => (None, None),
        PlanTaskStatus::InProgress => (Some(now), None),
        PlanTaskStatus::Completed | PlanTaskStatus::Cancelled => (None, Some(now)),
    };
    PlanTask { id, title, active_label, status, started_at, ended_at }
}

fn transition(task: &mut PlanTask, next: PlanTaskStatus, now: i64) {
    if task.status == next {
        if next == PlanTaskStatus::InProgress && task.started_at.is_none() {
            task.started_at = Some(now);
        }
        return;
    }
    match next {
        PlanTaskStatus::Pending => {
            task.ended_at = None;
            if task.status == PlanTaskStatus::InProgress {
                task.started_at = None;
            }
        }
        PlanTaskStatus::InProgress => {
            if task.started_at.is_none() {
                task.started_at = Some(now);
            }
            task.ended_at = None;
        }
        PlanTaskStatus::Completed | PlanTaskStatus::Cancelled => {
            task.ended_at = Some(now);
        }
    }
    task.status = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_incremental_lifecycle_tracks_timestamps() {
        let mut tracker = TaskPlanTracker::default();
        let list = tracker
            .apply(
                TaskPlanOp::Create {
                    id: "1".into(),
                    title: "Write a.txt".into(),
                    active_label: Some("Writing a.txt".into()),
                },
                1000,
            )
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, PlanTaskStatus::Pending);
        assert_eq!(list[0].started_at, None);

        let list = tracker
            .apply(
                TaskPlanOp::Update {
                    id: "1".into(),
                    title: None,
                    active_label: None,
                    status: Some(PlanTaskStatus::InProgress),
                },
                2000,
            )
            .unwrap();
        assert_eq!(list[0].status, PlanTaskStatus::InProgress);
        assert_eq!(list[0].started_at, Some(2000));
        assert_eq!(list[0].ended_at, None);

        // Redundant update preserves started_at and emits no duplicate change.
        assert!(
            tracker
                .apply(
                    TaskPlanOp::Update {
                        id: "1".into(),
                        title: None,
                        active_label: None,
                        status: Some(PlanTaskStatus::InProgress),
                    },
                    2500,
                )
                .is_none()
        );

        let list = tracker
            .apply(
                TaskPlanOp::Update {
                    id: "1".into(),
                    title: None,
                    active_label: None,
                    status: Some(PlanTaskStatus::Completed),
                },
                5000,
            )
            .unwrap();
        assert_eq!(list[0].status, PlanTaskStatus::Completed);
        assert_eq!(list[0].started_at, Some(2000));
        assert_eq!(list[0].ended_at, Some(5000));
        assert_eq!(list[0].active_label.as_deref(), Some("Writing a.txt"));

        // Starting a new plan at id "1" after all tasks finished resets cleanly.
        let fresh = tracker
            .apply(TaskPlanOp::Create { id: "1".into(), title: "New task".into(), active_label: None }, 6000)
            .unwrap();
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].title, "New task");
        assert_eq!(fresh[0].status, PlanTaskStatus::Pending);
    }

    #[test]
    fn replace_list_keys_by_position_and_title_preserving_timestamps() {
        let mut tracker = TaskPlanTracker::default();
        let d = |title: &str, status: PlanTaskStatus| PlanTaskDraft {
            id: None,
            title: title.into(),
            active_label: None,
            status,
        };

        let t1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    d("Step A", PlanTaskStatus::InProgress),
                    d("Step B", PlanTaskStatus::Pending),
                ]),
                1000,
            )
            .unwrap();
        assert_eq!(t1[0].id, "0:Step A");
        assert_eq!(t1[0].started_at, Some(1000));
        assert_eq!(t1[1].started_at, None);

        let t2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    d("Step A", PlanTaskStatus::Completed),
                    d("Step B", PlanTaskStatus::InProgress),
                ]),
                4000,
            )
            .unwrap();
        assert_eq!((t2[0].started_at, t2[0].ended_at), (Some(1000), Some(4000)));
        assert_eq!((t2[1].started_at, t2[1].ended_at), (Some(4000), None));

        let t3 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    d("Step A", PlanTaskStatus::Completed),
                    d("Step B", PlanTaskStatus::Completed),
                ]),
                7000,
            )
            .unwrap();
        assert_eq!((t3[0].started_at, t3[0].ended_at), (Some(1000), Some(4000)));
        assert_eq!((t3[1].started_at, t3[1].ended_at), (Some(4000), Some(7000)));
    }
}
