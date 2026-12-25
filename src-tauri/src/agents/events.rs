//! Normalized agent events emitted to the frontend on [`AGENT_EVENT_CHANNEL`].
//!
//! Every adapter (Claude Code stream-json, Antigravity, Codex, generic PTY) translates its native
//! output into these events, so the UI only ever deals with one protocol.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Single Tauri event channel carrying every [`AgentEventEnvelope`].
pub use crate::events::AGENT_EVENT_CHANNEL;

/// Supported agent families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentKind {
    ClaudeCode,
    Antigravity,
    Codex,
    Generic,
}

impl AgentKind {
    pub const ALL: [AgentKind; 4] =
        [AgentKind::ClaudeCode, AgentKind::Antigravity, AgentKind::Codex, AgentKind::Generic];

    pub fn as_str(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude_code",
            AgentKind::Antigravity => "antigravity",
            AgentKind::Codex => "codex",
            AgentKind::Generic => "generic",
        }
    }

    /// Unknown values map to [`AgentKind::Generic`].
    pub fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|k| k.as_str() == value).unwrap_or(AgentKind::Generic)
    }
}

/// Granular, live status of a thread (drives the Live Dock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ThreadStatus {
    Idle,
    Starting,
    Thinking,
    Reading,
    Editing,
    Running,
    AwaitingApproval,
    Done,
    Error,
    Cancelled,
}

impl ThreadStatus {
    /// Database / wire representation.
    pub fn as_str(self) -> &'static str {
        match self {
            ThreadStatus::Idle => "idle",
            ThreadStatus::Starting => "starting",
            ThreadStatus::Thinking => "thinking",
            ThreadStatus::Reading => "reading",
            ThreadStatus::Editing => "editing",
            ThreadStatus::Running => "running",
            ThreadStatus::AwaitingApproval => "awaiting_approval",
            ThreadStatus::Done => "done",
            ThreadStatus::Error => "error",
            ThreadStatus::Cancelled => "cancelled",
        }
    }

    pub const ALL: [ThreadStatus; 10] = [
        ThreadStatus::Idle,
        ThreadStatus::Starting,
        ThreadStatus::Thinking,
        ThreadStatus::Reading,
        ThreadStatus::Editing,
        ThreadStatus::Running,
        ThreadStatus::AwaitingApproval,
        ThreadStatus::Done,
        ThreadStatus::Error,
        ThreadStatus::Cancelled,
    ];

    /// Unknown values map to [`ThreadStatus::Idle`].
    pub fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.as_str() == value).unwrap_or(ThreadStatus::Idle)
    }

    /// SQL list of active statuses, for `status IN (...)` filters.
    pub fn active_sql_list() -> String {
        Self::ALL
            .into_iter()
            .filter(|s| s.is_active())
            .map(|s| format!("'{}'", s.as_str()))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// True while the agent process is doing work.
    pub fn is_active(self) -> bool {
        !matches!(self, ThreadStatus::Idle | ThreadStatus::Done | ThreadStatus::Error | ThreadStatus::Cancelled)
    }
}

/// Which stream a text delta belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DeltaChannel {
    Text,
    Thinking,
}

/// Token counters. Serialized as plain JSON numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TokenUsage {
    #[ts(type = "number")]
    pub input: u64,
    #[ts(type = "number")]
    pub output: u64,
    #[ts(type = "number")]
    pub cache_read: u64,
    #[ts(type = "number")]
    pub cache_write: u64,
    pub cost_usd: f64,
}

impl TokenUsage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn add(&mut self, other: &TokenUsage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.cost_usd += other.cost_usd;
    }
}

/// Normalized event produced by any agent adapter.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum AgentEvent {
    /// A user message was persisted on this chat (keeps other open windows and paired devices in sync).
    UserMessage {
        message_id: String,
        text: String,
        attachments: Vec<crate::attachments::Attachment>,
        #[serde(default)]
        from: Option<crate::db::chat::InterChatOrigin>,
    },
    /// Incremental assistant text (or thinking) for a message.
    MessageDelta { message_id: String, channel: DeltaChannel, text: String },
    /// A text/thinking item finished streaming (its full text is persisted).
    MessageCompleted { message_id: String },
    /// Output of a slash command run by the CLI itself, without the model (`/usage`, `/context`…).
    CommandOutput { message_id: String, name: String, text: String },
    /// A tool invocation started. `activity` is a short human label ("Édition de app.tsx").
    ToolCallStart {
        tool_call_id: String,
        name: String,
        input: serde_json::Value,
        activity: Option<String>,
        /// Set when a sub-agent made this call: the id of the tool call that launched the sub-agent.
        parent_tool_call_id: Option<String>,
    },
    /// A tool invocation finished (or moved to the background).
    ToolCallResult {
        tool_call_id: String,
        output: String,
        is_error: bool,
        /// Explicit tool status (`background` while running in the background, `cancelled` when killed/stopped;
        /// `None` derives `error`/`ok` from `is_error`).
        #[serde(default)]
        status: Option<crate::db::chat::ToolStatus>,
        /// Files the call modified, with their diff (edit tools only).
        changes: Vec<crate::agents::file_changes::FileChange>,
    },
    /// Number of background tasks currently running in this thread's live session (0 when none / session stopped).
    BackgroundTasksChanged { running: u32 },
    /// A background task finished and injected a notification turn (rendered as a compact system line).
    TaskNotification { message_id: String, status: crate::db::chat::ToolStatus, summary: String },
    /// The agent asks for approval before running a tool.
    PermissionRequest { request_id: String, tool_name: String, description: String, input: serde_json::Value },
    /// A pending permission request was answered (keeps other open windows and paired devices in sync).
    PermissionResolved { request_id: String, allow: bool },
    /// Usage of the latest turn plus the running total for the thread.
    TokenUsageUpdate {
        delta: TokenUsage,
        cumulative: TokenUsage,
        /// Total time of the turn (send → answer), in milliseconds.
        #[ts(type = "number | null")]
        duration_ms: Option<i64>,
        /// Effective permission mode the turn ran under (`"plan"` only when the whole turn stayed in Plan mode).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        permission_mode: Option<String>,
    },
    /// Current context window usage for this chat (last request's tokens, model's window size, observed
    /// auto-compaction threshold for this model, and last compaction timestamp when one happened).
    ContextUsage {
        #[ts(type = "number")]
        used_tokens: i64,
        #[ts(type = "number | null")]
        window_tokens: Option<i64>,
        compact_percent: Option<u8>,
        #[serde(default)]
        #[ts(type = "number | null")]
        compacted_at: Option<i64>,
    },
    /// Status transition; `detail` refines it (e.g. file name being edited).
    ThreadStatusChanged { status: ThreadStatus, detail: Option<String> },
    /// End of a turn, judged by the agent itself (its hidden summary line) — sent just before the final
    /// `ThreadStatusChanged`, for the notification.
    TurnSummary { outcome: crate::agents::summary::TurnOutcome, summary: String },
    /// The chat's title changed (renamed by the user or auto-titled from the agent's first answer).
    ThreadTitleChanged { title: String },
    /// The chat's permission mode changed (agent-initiated or live settings update).
    PermissionModeChanged {
        mode: String,
        #[serde(default)]
        plan_auto_approve: bool,
    },
    /// Error reported by the adapter or the process. `fatal` ends the thread.
    ThreadError {
        message: String,
        fatal: bool,
        /// Set when Neuron can offer the fix (install the CLI, sign in).
        issue: Option<crate::agents::access::AccessIssue>,
    },
    /// The chat's task plan / step list changed (full current list for `plan_id`; timestamps set on transitions).
    TaskPlanUpdated { plan_id: String, tasks: Vec<PlanTask> },
    /// Group chat: a participant's message or a notice was added.
    GroupItem { item: crate::db::chat::ChatItem },
    /// Group chat: participants, tasks or phase changed (full current state).
    GroupStateChanged { group: crate::db::groups::GroupState },
    /// A sub-agent started, progressed or ended: a Claude Code `Agent`/`Task` (its own tool calls carry
    /// `toolCallId` as `parentToolCallId`), or another agent CLI the agent started (`agents::subagents`): then
    /// `toolCallId` is the shell call that launched it, or `proc:<pid>` when only the process tree showed it.
    SubagentUpdate {
        tool_call_id: String,
        description: Option<String>,
        subagent_type: Option<String>,
        status: SubagentStatus,
        #[ts(type = "number | null")]
        tool_uses: Option<u64>,
        #[ts(type = "number | null")]
        tokens: Option<u64>,
        last_tool: Option<String>,
        #[serde(default)]
        source: SubagentSource,
        /// Agent CLI (`claude`, `codex`, `antigravity`, `gemini`…), for sources other than `task`; for a `task`, the
        /// agent whose own sub-agent it is when not Claude (`antigravity`).
        #[serde(default)]
        agent: Option<String>,
        /// Model running this sub-agent when known.
        #[serde(default)]
        model: Option<String>,
        /// Command line that started it.
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        pid: Option<u32>,
        /// Last lines it printed (when its command returned).
        #[serde(default)]
        output: Option<String>,
        /// Tool call of the chat during which it appeared (process-tree sub-agents), or that launched it (Antigravity:
        /// several sub-agents per call).
        #[serde(default)]
        parent_tool_call_id: Option<String>,
        /// Parent sub-agent node id when launched by another sub-agent (`None` = main agent of the chat).
        #[serde(default)]
        parent_node_id: Option<String>,
        /// Prompt or latest message sent to this sub-agent.
        #[serde(default)]
        prompt: Option<String>,
        /// Number of invocations / messages sent to this sub-agent node (1 on launch, incremented on follow-up).
        #[serde(default)]
        message_count: Option<u32>,
        /// Unix ms timestamp when this sub-agent started.
        #[serde(default)]
        #[ts(type = "number | null")]
        started_at: Option<i64>,
        /// Unix ms timestamp when this sub-agent finished (`None` while running).
        #[serde(default)]
        #[ts(type = "number | null")]
        ended_at: Option<i64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanTaskStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

/// One step of an agent's live task plan (Claude Code TaskCreate/Update, Codex todo_list, Antigravity update_steps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlanTask {
    pub id: String,
    pub title: String,
    pub active_label: Option<String>,
    pub status: PlanTaskStatus,
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    #[ts(type = "number | null")]
    pub ended_at: Option<i64>,
}

/// Where a sub-agent was seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SubagentSource {
    /// The CLI's own sub-agent (Claude Code `Agent`/`Task`).
    #[default]
    Task,
    /// A shell command that starts an agent CLI.
    Command,
    /// An agent CLI found among the chat's processes.
    Process,
}

impl SubagentSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SubagentSource::Task => "task",
            SubagentSource::Command => "command",
            SubagentSource::Process => "process",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "command" => SubagentSource::Command,
            "process" => SubagentSource::Process,
            _ => SubagentSource::Task,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SubagentStatus {
    Running,
    Completed,
    Failed,
}

impl SubagentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SubagentStatus::Running => "running",
            SubagentStatus::Completed => "completed",
            SubagentStatus::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "completed" => SubagentStatus::Completed,
            "failed" => SubagentStatus::Failed,
            _ => SubagentStatus::Running,
        }
    }
}

/// Payload emitted on [`AGENT_EVENT_CHANNEL`].
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentEventEnvelope {
    pub thread_id: String,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub ts: i64,
    pub event: AgentEvent,
}

macro_rules! sql_text_enum {
    ($ty:ty) => {
        impl rusqlite::types::FromSql for $ty {
            fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                value.as_str().map(<$ty>::parse)
            }
        }
        impl rusqlite::types::ToSql for $ty {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }
    };
}
sql_text_enum!(AgentKind);
sql_text_enum!(ThreadStatus);
sql_text_enum!(SubagentSource);
sql_text_enum!(SubagentStatus);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_wire_format_is_tagged_and_camel_case() {
        let env = AgentEventEnvelope {
            thread_id: "t1".into(),
            ts: 42,
            event: AgentEvent::ThreadStatusChanged {
                status: ThreadStatus::AwaitingApproval,
                detail: Some("Bash".into()),
            },
        };
        let json = serde_json::to_value(&env).unwrap();
        assert_eq!(json["threadId"], "t1");
        assert_eq!(json["event"]["kind"], "ThreadStatusChanged");
        assert_eq!(json["event"]["status"], "awaiting_approval");

        let delta = serde_json::to_value(AgentEvent::MessageDelta {
            message_id: "m".into(),
            channel: DeltaChannel::Text,
            text: "hi".into(),
        })
        .unwrap();
        assert_eq!(delta["messageId"], "m");
    }

    #[test]
    fn status_string_matches_serde() {
        for s in [ThreadStatus::AwaitingApproval, ThreadStatus::Editing, ThreadStatus::Done] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
    }
}
