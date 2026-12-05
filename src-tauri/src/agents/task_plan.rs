//! Live task plan state per chat: merges adapter plan updates and stamps start/end times on transitions.

use std::collections::HashSet;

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

/// Resulting plan snapshot emitted by [`TaskPlanTracker::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPlanChange {
    pub plan_id: String,
    pub tasks: Vec<PlanTask>,
    pub is_new: bool,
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
    plan_id: Option<String>,
    tasks: Vec<PlanTask>,
    new_turn: bool,
    archived_ids: HashSet<String>,
}

fn new_plan_id() -> String {
    format!("plan-{}", uuid::Uuid::new_v4())
}

impl TaskPlanTracker {
    pub fn from_persisted(plan_id: Option<String>, tasks: Vec<PlanTask>, new_turn: bool) -> Self {
        let has_tasks = !tasks.is_empty();
        Self { plan_id, tasks, new_turn: new_turn && has_tasks, archived_ids: HashSet::new() }
    }

    /// Marks that a new user prompt has started, so a subsequent unrelated or restarted plan gets its own card.
    pub fn mark_new_turn(&mut self) {
        if !self.tasks.is_empty() {
            self.new_turn = true;
        }
    }

    #[cfg(test)]
    pub fn tasks(&self) -> &[PlanTask] {
        &self.tasks
    }

    #[cfg(test)]
    pub fn plan_id(&self) -> Option<&str> {
        self.plan_id.as_deref()
    }

    fn all_finished(&self) -> bool {
        !self.tasks.is_empty()
            && self.tasks.iter().all(|t| matches!(t.status, PlanTaskStatus::Completed | PlanTaskStatus::Cancelled))
    }

    fn start_fresh(&mut self, archive_previous_ids: bool) {
        if archive_previous_ids {
            for task in self.tasks.drain(..) {
                self.archived_ids.insert(task.id);
            }
        } else {
            self.tasks.clear();
        }
        self.plan_id = Some(new_plan_id());
        self.new_turn = false;
    }

    fn ensure_plan_id(&mut self) -> bool {
        self.new_turn = false;
        if self.plan_id.is_none() {
            self.plan_id = Some(new_plan_id());
            true
        } else {
            false
        }
    }

    /// Applies `op` at timestamp `now` (Unix ms). Returns `Some(change)` when the plan changed or started anew.
    pub fn apply(&mut self, op: TaskPlanOp, now: i64) -> Option<TaskPlanChange> {
        let before = self.tasks.clone();
        let mut started_new = false;
        match op {
            TaskPlanOp::Create { id, title, active_label } => {
                let title = title.trim().to_string();
                if id.trim().is_empty() || title.is_empty() {
                    return None;
                }
                let active_label = clean_opt(active_label);
                if self.archived_ids.contains(&id) {
                    self.archived_ids.clear();
                }
                let all_finished = self.all_finished();
                let id_in_current = self.tasks.iter().any(|t| t.id == id);
                let reset_tasks = !self.tasks.is_empty()
                    && ((all_finished && (self.new_turn || id_in_current)) || (self.new_turn && id_in_current));
                if reset_tasks {
                    self.start_fresh(!id_in_current);
                    started_new = true;
                } else if self.ensure_plan_id() {
                    started_new = true;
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
                if self.tasks.iter().any(|t| t.id == id) {
                    if self.ensure_plan_id() {
                        started_new = true;
                    }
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
                    }
                } else {
                    let t = title?;
                    if !self.tasks.is_empty() && self.new_turn && self.all_finished() {
                        self.start_fresh(true);
                        started_new = true;
                    } else if self.ensure_plan_id() {
                        started_new = true;
                    }
                    let st = status.unwrap_or(PlanTaskStatus::Pending);
                    self.tasks.push(new_task(id, t, active_label, st, now));
                }
            }
            TaskPlanOp::SyncList(drafts) => {
                let cleaned: Vec<PlanTaskDraft> = drafts
                    .into_iter()
                    .filter_map(|mut d| {
                        d.title = d.title.trim().to_string();
                        if d.title.is_empty() {
                            return None;
                        }
                        let archived_done =
                            d.id.as_deref()
                                .map(str::trim)
                                .is_some_and(|id| !id.is_empty() && self.archived_ids.contains(id))
                                && matches!(d.status, PlanTaskStatus::Completed | PlanTaskStatus::Cancelled);
                        (!archived_done).then_some(d)
                    })
                    .collect();
                if cleaned.is_empty() {
                    return None;
                }
                if self.ensure_plan_id() {
                    started_new = true;
                }
                let prev = std::mem::take(&mut self.tasks);
                let mut next = Vec::with_capacity(cleaned.len());
                for (i, draft) in cleaned.into_iter().enumerate() {
                    let title = draft.title;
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
                let cleaned: Vec<PlanTaskDraft> = drafts
                    .into_iter()
                    .filter_map(|mut d| {
                        d.title = d.title.trim().to_string();
                        (!d.title.is_empty()).then_some(d)
                    })
                    .collect();
                if cleaned.is_empty() {
                    return None;
                }
                let all_finished = self.all_finished();
                if all_finished
                    && self.plan_id.is_some()
                    && cleaned.len() == self.tasks.len()
                    && cleaned.iter().zip(&self.tasks).all(|(d, t)| d.title == t.title && d.status == t.status)
                {
                    return None;
                }
                let has_overlap = cleaned.iter().any(|d| self.tasks.iter().any(|t| t.title == d.title));
                let completed_regressed = cleaned.iter().any(|d| {
                    matches!(d.status, PlanTaskStatus::Pending | PlanTaskStatus::InProgress)
                        && self.tasks.iter().any(|t| t.title == d.title && t.status == PlanTaskStatus::Completed)
                });
                let reset_tasks = !self.tasks.is_empty()
                    && ((all_finished && (self.new_turn || !has_overlap))
                        || (self.new_turn && (!has_overlap || completed_regressed)));
                if reset_tasks {
                    self.start_fresh(false);
                    started_new = true;
                } else if self.ensure_plan_id() {
                    started_new = true;
                }
                let prev = std::mem::take(&mut self.tasks);
                let mut matched = vec![false; prev.len()];
                let mut next = Vec::with_capacity(cleaned.len());
                for (i, draft) in cleaned.into_iter().enumerate() {
                    let title = draft.title;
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
                self.tasks = next;
            }
        }
        if (started_new || self.tasks != before) && !self.tasks.is_empty() {
            let plan_id = self.plan_id.clone()?;
            Some(TaskPlanChange { plan_id, tasks: self.tasks.clone(), is_new: started_new })
        } else {
            None
        }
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

    fn draft(title: &str, status: PlanTaskStatus) -> PlanTaskDraft {
        PlanTaskDraft { id: None, title: title.into(), active_label: None, status }
    }

    #[test]
    fn claude_incremental_lifecycle_tracks_timestamps() {
        let mut tracker = TaskPlanTracker::default();
        let c1 = tracker
            .apply(
                TaskPlanOp::Create {
                    id: "1".into(),
                    title: "Write a.txt".into(),
                    active_label: Some("Writing a.txt".into()),
                },
                1000,
            )
            .unwrap();
        assert!(c1.is_new);
        let p1 = c1.plan_id.clone();
        assert_eq!(c1.tasks.len(), 1);
        assert_eq!(c1.tasks[0].status, PlanTaskStatus::Pending);
        assert_eq!(c1.tasks[0].started_at, None);

        let c2 = tracker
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
        assert!(!c2.is_new);
        assert_eq!(c2.plan_id, p1);
        assert_eq!(c2.tasks[0].status, PlanTaskStatus::InProgress);
        assert_eq!(c2.tasks[0].started_at, Some(2000));
        assert_eq!(c2.tasks[0].ended_at, None);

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

        let c3 = tracker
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
        assert!(!c3.is_new);
        assert_eq!(c3.plan_id, p1);
        assert_eq!(c3.tasks[0].status, PlanTaskStatus::Completed);
        assert_eq!(c3.tasks[0].started_at, Some(2000));
        assert_eq!(c3.tasks[0].ended_at, Some(5000));
        assert_eq!(c3.tasks[0].active_label.as_deref(), Some("Writing a.txt"));

        // Starting a new plan at id "1" after all tasks finished resets cleanly with a new plan_id.
        let fresh = tracker
            .apply(TaskPlanOp::Create { id: "1".into(), title: "New task".into(), active_label: None }, 6000)
            .unwrap();
        assert!(fresh.is_new);
        assert_ne!(fresh.plan_id, p1);
        assert_eq!(fresh.tasks.len(), 1);
        assert_eq!(fresh.tasks[0].title, "New task");
        assert_eq!(fresh.tasks[0].status, PlanTaskStatus::Pending);
    }

    #[test]
    fn replace_list_keys_by_position_and_title_preserving_timestamps() {
        let mut tracker = TaskPlanTracker::default();

        let t1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::InProgress),
                    draft("Step B", PlanTaskStatus::Pending),
                ]),
                1000,
            )
            .unwrap();
        assert!(t1.is_new);
        let p1 = t1.plan_id.clone();
        assert_eq!(t1.tasks[0].id, "0:Step A");
        assert_eq!(t1.tasks[0].started_at, Some(1000));
        assert_eq!(t1.tasks[1].started_at, None);

        let t2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::Completed),
                    draft("Step B", PlanTaskStatus::InProgress),
                ]),
                4000,
            )
            .unwrap();
        assert!(!t2.is_new);
        assert_eq!(t2.plan_id, p1);
        assert_eq!((t2.tasks[0].started_at, t2.tasks[0].ended_at), (Some(1000), Some(4000)));
        assert_eq!((t2.tasks[1].started_at, t2.tasks[1].ended_at), (Some(4000), None));

        let t3 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::Completed),
                    draft("Step B", PlanTaskStatus::Completed),
                ]),
                7000,
            )
            .unwrap();
        assert!(!t3.is_new);
        assert_eq!(t3.plan_id, p1);
        assert_eq!((t3.tasks[0].started_at, t3.tasks[0].ended_at), (Some(1000), Some(4000)));
        assert_eq!((t3.tasks[1].started_at, t3.tasks[1].ended_at), (Some(4000), Some(7000)));
    }

    #[test]
    fn replace_list_creates_new_plan_across_turns() {
        let mut tracker = TaskPlanTracker::default();
        let c1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::Completed),
                    draft("Step B", PlanTaskStatus::Completed),
                ]),
                1000,
            )
            .unwrap();
        assert!(c1.is_new);

        tracker.mark_new_turn();
        let c2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step C", PlanTaskStatus::InProgress),
                    draft("Step D", PlanTaskStatus::Pending),
                ]),
                2000,
            )
            .unwrap();
        assert!(c2.is_new);
        assert_ne!(c2.plan_id, c1.plan_id);
        assert_eq!(c2.tasks.len(), 2);
        assert_eq!(c2.tasks[0].title, "Step C");
    }

    #[test]
    fn replace_list_unfinished_new_turn_unrelated_starts_new_plan() {
        let mut tracker = TaskPlanTracker::default();
        let c1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Old step 1", PlanTaskStatus::Completed),
                    draft("Old step 2", PlanTaskStatus::InProgress),
                ]),
                1000,
            )
            .unwrap();

        tracker.mark_new_turn();
        let c2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("New step 1", PlanTaskStatus::InProgress),
                    draft("New step 2", PlanTaskStatus::Pending),
                ]),
                2000,
            )
            .unwrap();
        assert!(c2.is_new);
        assert_ne!(c2.plan_id, c1.plan_id);
        assert_eq!(c2.tasks[0].title, "New step 1");
    }

    #[test]
    fn replace_list_unfinished_new_turn_overlapping_continues_same_plan() {
        let mut tracker = TaskPlanTracker::default();
        let c1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::Completed),
                    draft("Step B", PlanTaskStatus::Pending),
                ]),
                1000,
            )
            .unwrap();

        tracker.mark_new_turn();
        let c2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::Completed),
                    draft("Step B", PlanTaskStatus::InProgress),
                ]),
                2000,
            )
            .unwrap();
        assert!(!c2.is_new);
        assert_eq!(c2.plan_id, c1.plan_id);
        assert_eq!(c2.tasks[1].status, PlanTaskStatus::InProgress);
        assert_eq!(c2.tasks[1].started_at, Some(2000));
    }

    #[test]
    fn replace_list_unfinished_new_turn_regressed_completed_starts_new_plan() {
        let mut tracker = TaskPlanTracker::default();
        let c1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::Completed),
                    draft("Step B", PlanTaskStatus::Pending),
                ]),
                1000,
            )
            .unwrap();

        tracker.mark_new_turn();
        let c2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Step A", PlanTaskStatus::InProgress),
                    draft("Step B", PlanTaskStatus::Pending),
                ]),
                2000,
            )
            .unwrap();
        assert!(c2.is_new);
        assert_ne!(c2.plan_id, c1.plan_id);
        assert_eq!(c2.tasks[0].started_at, Some(2000));
    }

    #[test]
    fn replace_list_same_turn_replan_and_completion_semantics() {
        let mut tracker = TaskPlanTracker::default();
        let c1 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Initial 1", PlanTaskStatus::InProgress),
                    draft("Initial 2", PlanTaskStatus::Pending),
                ]),
                1000,
            )
            .unwrap();

        // Same turn, unfinished: replaces in place on the same plan_id.
        let c2 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Revised 1", PlanTaskStatus::InProgress),
                    draft("Revised 2", PlanTaskStatus::Pending),
                ]),
                2000,
            )
            .unwrap();
        assert!(!c2.is_new);
        assert_eq!(c2.plan_id, c1.plan_id);
        assert_eq!(c2.tasks[0].title, "Revised 1");

        // Finish the plan.
        let c3 = tracker
            .apply(
                TaskPlanOp::ReplaceList(vec![
                    draft("Revised 1", PlanTaskStatus::Completed),
                    draft("Revised 2", PlanTaskStatus::Completed),
                ]),
                3000,
            )
            .unwrap();
        assert!(!c3.is_new);
        assert_eq!(c3.plan_id, c1.plan_id);

        // Re-sending the identical finished list is a no-op.
        assert!(
            tracker
                .apply(
                    TaskPlanOp::ReplaceList(vec![
                        draft("Revised 1", PlanTaskStatus::Completed),
                        draft("Revised 2", PlanTaskStatus::Completed),
                    ]),
                    3500,
                )
                .is_none()
        );

        // Same turn, brand-new unrelated plan after completion starts a new plan.
        let c4 = tracker
            .apply(TaskPlanOp::ReplaceList(vec![draft("Followup 1", PlanTaskStatus::InProgress)]), 4000)
            .unwrap();
        assert!(c4.is_new);
        assert_ne!(c4.plan_id, c1.plan_id);
    }

    #[test]
    fn claude_new_turn_increments_and_archives_completed_ids() {
        let mut tracker = TaskPlanTracker::default();
        let mut p1 = None;
        for (i, title) in ["One", "Two", "Three"].into_iter().enumerate() {
            let id = (i + 1).to_string();
            let ch = tracker
                .apply(TaskPlanOp::Create { id: id.clone(), title: title.into(), active_label: None }, 1000)
                .unwrap();
            p1.get_or_insert(ch.plan_id);
            tracker
                .apply(
                    TaskPlanOp::Update { id, title: None, active_label: None, status: Some(PlanTaskStatus::Completed) },
                    2000,
                )
                .unwrap();
        }
        let p1 = p1.unwrap();

        tracker.mark_new_turn();
        // Turn 2 creates #4 without restarting at #1.
        let c2 = tracker
            .apply(TaskPlanOp::Create { id: "4".into(), title: "Four".into(), active_label: None }, 3000)
            .unwrap();
        assert!(c2.is_new);
        assert_ne!(c2.plan_id, p1);
        assert_eq!(c2.tasks.len(), 1);
        assert_eq!(c2.tasks[0].id, "4");

        // TaskList returns #1..#4 (CLI session holds all); archived completed #1..#3 are ignored.
        let sync = tracker
            .apply(
                TaskPlanOp::SyncList(vec![
                    PlanTaskDraft {
                        id: Some("1".into()),
                        title: "One".into(),
                        active_label: None,
                        status: PlanTaskStatus::Completed,
                    },
                    PlanTaskDraft {
                        id: Some("2".into()),
                        title: "Two".into(),
                        active_label: None,
                        status: PlanTaskStatus::Completed,
                    },
                    PlanTaskDraft {
                        id: Some("3".into()),
                        title: "Three".into(),
                        active_label: None,
                        status: PlanTaskStatus::Completed,
                    },
                    PlanTaskDraft {
                        id: Some("4".into()),
                        title: "Four".into(),
                        active_label: None,
                        status: PlanTaskStatus::InProgress,
                    },
                ]),
                4000,
            )
            .unwrap();
        assert!(!sync.is_new);
        assert_eq!(sync.plan_id, c2.plan_id);
        assert_eq!(sync.tasks.len(), 1);
        assert_eq!(sync.tasks[0].id, "4");
        assert_eq!(sync.tasks[0].status, PlanTaskStatus::InProgress);

        // Complete #4, then simulate a resumed session that restarts numbering at #1.
        tracker
            .apply(
                TaskPlanOp::Update {
                    id: "4".into(),
                    title: None,
                    active_label: None,
                    status: Some(PlanTaskStatus::Completed),
                },
                5000,
            )
            .unwrap();
        tracker.mark_new_turn();
        let c3 = tracker
            .apply(TaskPlanOp::Create { id: "1".into(), title: "Restarted One".into(), active_label: None }, 6000)
            .unwrap();
        assert!(c3.is_new);
        assert_ne!(c3.plan_id, c2.plan_id);
        assert_eq!(c3.tasks.len(), 1);
        assert_eq!(c3.tasks[0].id, "1");
        assert_eq!(c3.tasks[0].title, "Restarted One");
    }
}
