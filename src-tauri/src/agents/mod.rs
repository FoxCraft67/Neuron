//! Multi-agent engine.
//!
//! - [`AgentAdapter`]: starts an agent CLI as a long-lived session for one thread.
//! - Adapters translate their native output into [`AdapterEvent`]s (internal, richer than the UI events).
//! - [`registry::AgentRegistry`] owns running sessions and runs one *pump* task per thread that persists
//!   adapter events to SQLite and emits normalized [`events::AgentEvent`]s to the frontend.

pub mod access;
pub mod activity;
pub mod antigravity;
pub mod catalog;
pub mod claude;
pub mod cli_updates;
pub mod codex;
pub mod events;
pub mod extensions;
pub mod file_changes;
pub mod generic;
pub mod local_commands;
pub mod oneshot;
pub mod proc_watch;
pub mod process;
pub mod registry;
pub mod slash;
pub mod subagents;
pub mod summary;
pub mod task_plan;

use std::path::PathBuf;

use serde_json::Value;
use tokio::sync::mpsc;

use crate::agents::events::{AgentKind, DeltaChannel, ThreadStatus, TokenUsage};
use crate::error::AppResult;

/// Everything needed to start (or resume) a session for a thread.
#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub thread_id: String,
    pub cwd: PathBuf,
    pub model: Option<String>,
    /// Reasoning effort (agent-specific levels; None = CLI default).
    pub effort: Option<String>,
    pub permission_mode: String,
    /// Agent-native session id to resume (e.g. Claude Code `session_id`).
    pub resume: Option<String>,
    /// Extra context appended to the agent's system prompt (Phase 3: project context + memory).
    pub append_system_prompt: Option<String>,
    /// Neuron's memory MCP server, offered to the agent for this session (Phase 4).
    pub mcp: Option<crate::memory::mcp::McpLaunch>,
    /// Neuron's cross-device workspace MCP server (when acting on another paired device).
    pub remote_mcp: Option<crate::remote::mcp::RemoteMcpLaunch>,
    /// Scoped per-session control channel token passed via `NEURON_MCP_TOKEN` to MCP servers only.
    pub mcp_token: Option<String>,
    /// Root folder of the chat's Neuron project (None outside a project or in remote workspace scratch mode).
    pub project_dir: Option<PathBuf>,
    /// Neuron's attachments folder (`<data_dir>/attachments`), pre-approved read-only for CLIs that open
    /// attached files with their own file tool (Antigravity).
    pub attachments_dir: Option<PathBuf>,
    /// Generic CLI to run (AgentKind::Generic), resolved from Paramètres by the chat's model id.
    pub generic: Option<crate::app_settings::GenericCliProfile>,
    /// Last seen default built-in tools from Claude Code's `system/init` (excluding MCP and Task* plan tools).
    /// When non-empty, Claude Code is started with `--tools=<defaults>,TaskCreate,TaskGet,TaskList,TaskUpdate`.
    pub claude_default_tools: Vec<String>,
}

/// A user message: text plus attached files (Neuron's copies, see `attachments`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserTurn {
    pub text: String,
    pub attachments: Vec<crate::attachments::Attachment>,
}

impl From<String> for UserTurn {
    fn from(text: String) -> Self {
        Self { text, attachments: Vec::new() }
    }
}

impl From<&str> for UserTurn {
    fn from(text: &str) -> Self {
        Self { text: text.to_string(), attachments: Vec::new() }
    }
}

impl UserTurn {
    /// The text plus the paths of the attachments the agent does not receive natively.
    pub fn text_with_note(&self, native: impl Fn(&crate::attachments::Attachment) -> bool) -> String {
        let rest: Vec<&crate::attachments::Attachment> = self.attachments.iter().filter(|a| !native(a)).collect();
        format!("{}{}", self.text, crate::attachments::note(&rest))
    }
}

/// An earlier `/btw` of the chat: the CLI keeps no trace of them, so each new one carries the previous ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideExchange {
    pub question: String,
    pub response: String,
}

/// Commands sent to a running session.
#[derive(Debug, Clone)]
pub enum SessionCommand {
    /// A new user turn.
    Prompt(UserTurn),
    /// Answer to a pending permission request.
    Permission(PermissionDecision),
    /// Ask the agent to stop the current turn (keeps the session alive when supported).
    Interrupt,
    /// Switch the permission mode of the running session (Claude Code & Antigravity; others restart instead).
    SetMode(String),
    /// Switch the model and/or reasoning effort of a running session live (Antigravity ACP).
    SetConfig { model: Option<String>, effort: Option<String> },
    /// `/btw`: a question answered from the conversation without touching the current turn (Claude Code, Antigravity).
    SideQuestion { request_id: String, question: String, history: Vec<SideExchange> },
    /// Close stdin and terminate the process.
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct PermissionDecision {
    pub request_id: String,
    pub allow: bool,
    /// Original tool input, echoed back on allow.
    pub input: Value,
    pub message: Option<String>,
    /// On allow: permission mode to switch to (approving a plan: `acceptEdits`, `auto`, `manual`).
    pub mode: Option<String>,
}

/// One usage window reported by the agent's provider (e.g. Claude 5-hour / 7-day limits).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RateLimitWindow {
    pub window: String,
    /// 0–1.
    pub utilization: f64,
    /// Unix ms.
    pub resets_at: Option<i64>,
    /// Quota group when the provider has several (Antigravity: « Gemini Models », « Claude and GPT models »…).
    pub group: Option<String>,
    /// Model names sharing this group's quota.
    pub models: Vec<String>,
}

/// Terminal outcome of a background task (Claude Code `<task-notification>` / `KillShell` / `TaskStop`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundTaskStatus {
    Completed,
    Failed,
    Killed,
}

impl BackgroundTaskStatus {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("completed" | "done" | "ok" | "success") => Self::Completed,
            Some("killed" | "stopped" | "cancelled" | "canceled") => Self::Killed,
            Some("failed" | "error") => Self::Failed,
            None => Self::Completed,
            Some(_) => Self::Failed,
        }
    }

    pub fn to_tool_status(self) -> crate::db::chat::ToolStatus {
        match self {
            Self::Completed => crate::db::chat::ToolStatus::Ok,
            Self::Failed => crate::db::chat::ToolStatus::Error,
            Self::Killed => crate::db::chat::ToolStatus::Cancelled,
        }
    }
}

/// Normalized events produced by adapters, consumed by the registry pump.
#[derive(Debug, Clone, PartialEq)]
pub enum AdapterEvent {
    SessionInit {
        session_ref: String,
        model: Option<String>,
    },
    /// Built-in default tools reported by Claude Code's `system/init` (MCP and task-plan tools stripped), with the
    /// CLI version that reported them.
    ClaudeDefaultTools {
        tools: Vec<String>,
        version: Option<String>,
    },
    /// Live task plan update from an agent (Claude TaskCreate/Update/List/Get, Codex todo_list, agy update_steps).
    TaskPlan(task_plan::TaskPlanOp),
    Status {
        status: ThreadStatus,
        detail: Option<String>,
    },
    TextDelta {
        item_id: String,
        channel: DeltaChannel,
        text: String,
    },
    /// A text/thinking block is complete (full text, for persistence).
    BlockCompleted {
        item_id: String,
        channel: DeltaChannel,
        text: String,
    },
    /// The agent's permission mode changed (plan approved, `EnterPlanMode`, live switch). Neuron's id.
    ModeChanged(String),
    /// The active model changed live in a running session (Antigravity ACP `config_option_update`).
    ModelChanged(String),
    /// Output of a command the CLI ran itself, without the model (Claude Code `/usage`, `/context`…).
    /// `name` is without the leading slash; `text` may be empty.
    CommandOutput {
        item_id: String,
        name: String,
        text: String,
    },
    /// Answer to a [`SessionCommand::SideQuestion`] (`Err`: the CLI's error message).
    SideAnswer {
        request_id: String,
        answer: Result<String, String>,
    },
    /// `parent_id`: set for calls made by a sub-agent (id of the call that launched it).
    ToolCallStart {
        id: String,
        name: String,
        input: Value,
        parent_id: Option<String>,
    },
    Subagent {
        tool_call_id: String,
        description: Option<String>,
        subagent_type: Option<String>,
        status: crate::agents::events::SubagentStatus,
        tool_uses: Option<u64>,
        tokens: Option<u64>,
        last_tool: Option<String>,
        /// Agent whose own sub-agent it is, when not Claude (`antigravity`).
        agent: Option<String>,
        /// Model running this sub-agent when known.
        model: Option<String>,
        /// Call that launched it when its id is not that call's (several sub-agents per call).
        parent_id: Option<String>,
        /// Parent sub-agent node id when launched by another sub-agent (`None` = main agent).
        parent_node_id: Option<String>,
        /// Prompt or latest message sent to this sub-agent.
        prompt: Option<String>,
        /// Latest output / summary produced by this sub-agent.
        output: Option<String>,
        /// Number of invocations / messages sent to this sub-agent node (1 on launch, incremented on follow-up).
        message_count: Option<u32>,
    },
    ToolCallResult {
        id: String,
        output: String,
        is_error: bool,
    },
    /// A tool call with `run_in_background: true` returned its launch notice and keeps running in the background.
    BackgroundTaskStarted {
        tool_call_id: String,
        task_id: Option<String>,
        output: String,
    },
    /// A background task finished (from a `<task-notification>` turn or a `KillShell`/`TaskStop` call).
    BackgroundTaskFinished {
        tool_call_id: Option<String>,
        task_id: Option<String>,
        status: BackgroundTaskStatus,
        summary: Option<String>,
        output_file: Option<String>,
        /// True when emitted from a `<task-notification>` user turn (shown as a compact system line in the chat).
        from_notification: bool,
    },
    PermissionRequest {
        request_id: String,
        tool_name: String,
        description: String,
        input: Value,
        tool_use_id: Option<String>,
    },
    /// End of a turn with its usage.
    TurnComplete {
        usage: TokenUsage,
        duration_ms: Option<i64>,
        error: Option<String>,
    },
    /// Context window usage reported by the CLI (tokens of the last request and model's window size when known).
    ContextUsage {
        used_tokens: i64,
        window_tokens: Option<i64>,
    },
    /// The CLI compacted the conversation context (Claude Code `system/compact_boundary`).
    ContextCompacted {
        trigger: Option<String>,
        pre_tokens: Option<i64>,
        post_tokens: Option<i64>,
    },
    RateLimits(Vec<RateLimitWindow>),
    /// Recoverable adapter problem (unparseable line, unexpected payload…).
    Warning(String),
    /// The process exited.
    Exited {
        code: Option<i32>,
        stderr_tail: String,
    },
}

/// Handle to a running session.
pub struct SessionHandle {
    pub commands: mpsc::UnboundedSender<SessionCommand>,
    pub events: mpsc::UnboundedReceiver<AdapterEvent>,
    /// OS process id, for forced termination of the whole process tree.
    pub pid: Option<u32>,
    /// Adapters that start one process per turn (Codex, generic CLIs): pid of the current one (0 = none), for
    /// the sub-agent process watch.
    pub turn_pid: Option<TurnPid>,
}

/// Pid of a per-turn process, shared between an adapter and the registry.
pub type TurnPid = std::sync::Arc<std::sync::atomic::AtomicU32>;

/// A CLI agent integration.
pub trait AgentAdapter: Send + Sync {
    fn kind(&self) -> AgentKind;
    /// The CLI accepts extra system instructions (`SessionSpec::append_system_prompt`). Otherwise the project
    /// context is sent as a preamble of the first message.
    fn supports_system_prompt(&self) -> bool {
        false
    }
    /// Spawn the agent process for `spec`. Must not block: I/O runs on background tasks.
    fn start(&self, spec: &SessionSpec) -> AppResult<SessionHandle>;
}

/// Kill a process and all its children (agents spawn shells, servers, …).
pub fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        // Agents run in their own process group (`process::command`): signal the whole group, then force it.
        let group = format!("-{pid}");
        let _ = std::process::Command::new("kill").args(["-TERM", "--", &group]).status();
        let _ = std::process::Command::new("kill").args(["-TERM", &pid.to_string()]).status();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &group])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
    }
}
