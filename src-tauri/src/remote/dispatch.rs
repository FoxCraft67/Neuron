//! Requests from a paired device, run by the same functions as the local frontend's `invoke` calls.
//!
//! Deny by default: only the commands listed in [`required_level`] can be called remotely, each with the minimum
//! [`AccessLevel`] it needs. Native dialogs, opening files/folders on this machine, installing or signing in the
//! CLIs, app settings, notifications and windows are never exposed.

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::commands::{dashboard, extensions, groups, memory, projects, threads};
use crate::db::remote::AccessLevel;
use crate::error::{AppError, AppResult};
use crate::state::{AppState, Shared};

/// Permission modes safe for `Chat`-level paired devices. Anything else (`bypassPermissions`, `auto`, `dontAsk`,
/// or unknown modes) requires `AccessLevel::Full`.
fn is_elevated_mode(mode: Option<&str>) -> bool {
    mode.is_some_and(|m| !matches!(m, "manual" | "plan" | "acceptEdits"))
}

/// Returns the trimmed non-empty `grantId` string when present, or `None`.
fn non_empty_grant(args: &Value) -> Option<&str> {
    args.get("grantId").and_then(Value::as_str).map(str::trim).filter(|g| !g.is_empty())
}

/// Minimum level a remote call needs, `None` when the command is not available remotely. Some arguments raise
/// the level: « Tout autoriser » and an arbitrary working directory need [`AccessLevel::Full`].
///
/// Note: `subscribe_events` is intentionally not dispatched here — it configures per-connection event filtering
/// and is intercepted directly in [`crate::remote::node::Node`] (allowed at [`AccessLevel::Read`], i.e. for any
/// paired client) before reaching `Backend::call`.
pub fn required_level(method: &str, args: &Value) -> Option<AccessLevel> {
    required_level_for("", method, args)
}

pub fn required_level_for(client: &str, method: &str, args: &Value) -> Option<AccessLevel> {
    use AccessLevel::{Chat, Full, Read};
    let str_at = |pointer: &str| args.pointer(pointer).and_then(Value::as_str);
    let level = match method {
        "dashboard_snapshot"
        | "usage_report"
        | "refresh_quotas"
        | "list_projects"
        | "list_threads"
        | "get_thread"
        | "get_thread_history"
        | "get_group_work"
        | "get_thread_subagents"
        | "running_threads"
        | "prompt_history"
        | "default_cwd"
        | "list_slash_commands"
        | "list_models"
        | "agent_access"
        | "list_agent_extensions"
        | "read_skill_file"
        | "agent_images"
        | "project_context"
        | "project_overview"
        | "thread_context"
        | "list_memories"
        | "search_memories"
        | "search_messages"
        | "read_attachment"
        | "remote_capabilities" => Read,
        // Another device's agent acting on this device's chats (`neuron_chats` / `neuron_chats_send`).
        "interchat" => match str_at("/op") {
            Some(
                "list" | "read" | "search" | "diffs" | "plan" | "subagents" | "tool_output" | "wait" | "wait_multi",
            ) => Read,
            Some("send") => {
                if crate::agents::local_commands::is_mutating_slash(str_at("/args/text").unwrap_or("")) {
                    Full
                } else {
                    Chat
                }
            }
            Some("start") => {
                if crate::agents::local_commands::is_mutating_slash(str_at("/args/prompt").unwrap_or("")) {
                    Full
                } else {
                    Chat
                }
            }
            Some("stop") => Chat,
            _ => return None,
        },
        "workspace_context" => {
            if non_empty_grant(args).is_some() {
                Read
            } else {
                Full
            }
        }
        "workspace_op" => {
            if non_empty_grant(args).is_some() {
                Chat
            } else {
                Full
            }
        }
        "create_thread" | "create_group_chat" => {
            // A folder of the remote device's choosing (not one of its projects) = run an agent anywhere.
            let anywhere = args.pointer("/input/cwd").is_some_and(|v| !v.is_null());
            // Targeting a third-party workspace from this host requires Full (prevents lateral movement).
            // Direction 2 (a Chat client delegating back to its own workspace with an explicit grant) stays at Chat.
            let foreign_workspace = match args.pointer("/input/workspace") {
                Some(ws) if !ws.is_null() => {
                    let target_self = !client.is_empty()
                        && ws.get("deviceId").and_then(Value::as_str) == Some(client)
                        && ws.get("grantId").and_then(Value::as_str).is_some_and(|g| !g.trim().is_empty());
                    !target_self
                }
                _ => false,
            };
            let bypass = is_elevated_mode(str_at("/input/permissionMode"))
                || args.pointer("/input/planAutoApprove").and_then(Value::as_bool) == Some(true)
                || crate::agents::local_commands::is_mutating_slash(str_at("/input/prompt").unwrap_or(""));
            if anywhere || foreign_workspace || bypass { Full } else { Chat }
        }
        "update_thread_settings" => {
            let bypass = is_elevated_mode(str_at("/settings/permissionMode"))
                || args.pointer("/settings/planAutoApprove").and_then(Value::as_bool) == Some(true);
            if bypass { Full } else { Chat }
        }
        "respond_permission" => {
            if is_elevated_mode(str_at("/mode")) {
                Full
            } else {
                Chat
            }
        }
        "send_message" => {
            if crate::agents::local_commands::is_mutating_slash(str_at("/text").unwrap_or("")) {
                Full
            } else {
                Chat
            }
        }
        "paste_attachment"
        | "continue_group"
        | "set_group_turns"
        | "stop_thread"
        | "rename_thread"
        | "restore_thread"
        | "set_thread_pinned"
        | "set_thread_archived" => Chat,
        // Browsing folders shows the host's disk: same level as creating a project there.
        // Saving `.neuron/context.md` injects into future system prompts, matching memory edits (Full).
        "save_project_context"
        | "delete_thread"
        | "move_thread"
        | "create_project"
        | "create_project_folder"
        | "rename_project"
        | "list_directory"
        | "delete_project"
        | "create_memory"
        | "update_memory"
        | "delete_memory"
        | "update_provider" => Full,
        _ => return None,
    };
    Some(level)
}

/// One argument by its camelCase name (a missing optional argument is `None`).
pub(crate) fn arg<T: DeserializeOwned>(args: &Value, key: &str) -> AppResult<T> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|e| AppError::Invalid(format!("{key}: {e}")))
}

pub(crate) fn json<T: serde::Serialize>(value: T) -> AppResult<Value> {
    Ok(serde_json::to_value(value)?)
}

/// A file of a chat (attachment, image its agent made) for a paired device to display.
async fn read_attachment(
    state: &AppState,
    thread_id: String,
    path: String,
) -> AppResult<crate::attachments::SharedFile> {
    let root = crate::attachments::root(&state.paths.data_dir);
    let id = thread_id.clone();
    let (thread, assistant_texts) = state
        .db
        .call(move |c| {
            let thread = crate::db::threads::get(c, &id)?;
            let texts = if thread.is_some() { crate::db::chat::assistant_message_texts(c, &id)? } else { Vec::new() };
            Ok((thread, texts))
        })
        .await?;
    let thread = thread.ok_or_else(|| AppError::NotFound(format!("thread {thread_id}")))?;
    let cwd = thread.cwd.map(std::path::PathBuf::from);
    tokio::task::spawn_blocking(move || {
        // Fast path: regular attachments and in-cwd images don't need to scan assistant messages.
        if let Ok(file) = crate::attachments::read_shared(&root, cwd.as_deref(), &path) {
            return Ok(file);
        }
        let cited = crate::attachments::cited_image_paths(&assistant_texts, cwd.as_deref());
        crate::attachments::read_shared_with_cited(&root, cwd.as_deref(), &cited, &path)
    })
    .await?
}

/// Runs a remote call with the caller's level.
pub async fn call(state: &Shared, client: &str, level: AccessLevel, method: &str, args: Value) -> AppResult<Value> {
    let Some(needed) = required_level_for(client, method, &args) else {
        return Err(AppError::Invalid(crate::tr!(
            "« {method} » n'est pas disponible depuis un autre appareil",
            "“{method}” is not available from another device"
        )));
    };
    if level < needed {
        return Err(AppError::Invalid(crate::tr!(
            "droits insuffisants pour « {method} » (accordés : {}, requis : {})",
            "not allowed to run “{method}” (granted: {}, needed: {})",
            level.as_str(),
            needed.as_str()
        )));
    }
    let a = &args;
    match method {
        "interchat" => {
            let op: String = arg(a, "op")?;
            let origin: Option<crate::db::chat::InterChatOrigin> = arg(a, "origin")?;
            crate::interchat::serve_remote(state, client, &op, a.get("args").cloned().unwrap_or(Value::Null), origin)
                .await
        }
        "remote_capabilities" => {
            let settings = state.db.call(|c| crate::remote::load_settings(c)).await?;
            json(crate::remote::workspace::capabilities(&settings))
        }
        "workspace_op" => {
            let grant_id: Option<String> = arg(a, "grantId")?;
            if grant_id.as_deref().is_some_and(|g| g.trim().is_empty()) {
                return Err(AppError::Invalid(crate::tr!("identifiant d'accès vide", "empty grant id")));
            }
            let read_only: Option<bool> = arg(a, "readOnly")?;
            let op: crate::remote::workspace::WorkspaceOp = arg(a, "op")?;
            let res = match non_empty_grant(a) {
                Some(gid) => {
                    crate::remote::workspace::execute_with_grant(state, client, gid, read_only.unwrap_or(false), op)
                        .await?
                }
                None => {
                    let root_cwd: String = arg(a, "rootCwd")?;
                    crate::remote::workspace::execute_as_host(state, &root_cwd, read_only.unwrap_or(false), op).await?
                }
            };
            json(res)
        }
        "workspace_context" => {
            let grant_id: Option<String> = arg(a, "grantId")?;
            if grant_id.as_deref().is_some_and(|g| g.trim().is_empty()) {
                return Err(AppError::Invalid(crate::tr!("identifiant d'accès vide", "empty grant id")));
            }
            let project_name: Option<String> = arg(a, "projectName")?;
            let bundle = match non_empty_grant(a) {
                Some(gid) => {
                    crate::remote::workspace::build_context_with_grant(state, client, gid, project_name).await?
                }
                None => {
                    let root_cwd: String = arg(a, "rootCwd")?;
                    crate::remote::workspace::build_context_as_host(state, &root_cwd, project_name).await?
                }
            };
            json(bundle)
        }
        "dashboard_snapshot" => json(dashboard::dashboard_snapshot_inner(state, arg(a, "range")?).await?),
        "usage_report" => json(dashboard::usage_report_inner(state, arg(a, "range")?).await?),
        "refresh_quotas" => json(dashboard::refresh_quotas_inner(state).await?),
        "update_provider" => json(dashboard::update_provider_inner(state, arg(a, "update")?).await?),
        "list_projects" => json(dashboard::list_projects_inner(state).await?),
        "list_threads" => json(dashboard::list_threads_inner(state, arg(a, "limit")?).await?),
        "get_thread" => json(dashboard::get_thread_inner(state, arg(a, "id")?).await?),

        "create_thread" => json(threads::create_thread_inner(state, arg(a, "input")?).await?),
        "create_group_chat" => json(groups::create_group_chat_inner(state, arg(a, "input")?).await?),
        "send_message" => json(
            threads::send_message_inner(state, arg(a, "threadId")?, arg(a, "text")?, arg(a, "attachments")?).await?,
        ),
        "list_slash_commands" => {
            let agent = arg(a, "agent")?;
            let cwd: Option<String> = arg(a, "cwd")?;
            // Prevent Read/Chat clients from probing arbitrary host directories or spawning CLIs there.
            if level < AccessLevel::Full
                && let Some(ref raw) = cwd
                && !raw.trim().is_empty()
            {
                let allowed = is_known_workspace_dir(state, raw).await?;
                if !allowed {
                    return Err(AppError::Invalid(crate::tr!(
                        "dossier non autorisé pour list_slash_commands",
                        "folder not allowed for list_slash_commands"
                    )));
                }
            }
            json(threads::list_slash_commands_inner(state, agent, cwd).await?)
        }
        "paste_attachment" => {
            json(threads::paste_attachment_inner(state, arg(a, "name")?, arg(a, "mime")?, arg(a, "data")?).await?)
        }
        "respond_permission" => json(
            threads::respond_permission_inner(
                state,
                arg(a, "threadId")?,
                arg(a, "requestId")?,
                arg(a, "allow")?,
                arg(a, "mode")?,
                arg(a, "answers")?,
            )
            .await?,
        ),
        "continue_group" => json(groups::continue_group_inner(state, arg(a, "threadId")?, arg(a, "memberId")?).await?),
        "set_group_turns" => {
            json(groups::set_group_turns_inner(state, arg(a, "threadId")?, arg(a, "maxTurns")?).await?)
        }
        "get_group_work" => {
            json(groups::get_group_work_inner(state, arg(a, "memberId")?, arg(a, "fromSeq")?, arg(a, "toSeq")?).await?)
        }
        "stop_thread" => json(threads::stop_thread_inner(state, arg(a, "threadId")?).await?),
        "get_thread_history" => json(threads::get_thread_history_inner(state, arg(a, "threadId")?).await?),
        "get_thread_subagents" => json(threads::get_thread_subagents_inner(state, arg(a, "threadId")?).await?),
        "rename_thread" => json(threads::rename_thread_inner(state, arg(a, "threadId")?, arg(a, "title")?).await?),
        "delete_thread" => json(threads::delete_thread_inner(state, arg(a, "threadId")?).await?),
        "restore_thread" => json(threads::restore_thread_inner(state, arg(a, "threadId")?).await?),
        "set_thread_pinned" => {
            json(threads::set_thread_pinned_inner(state, arg(a, "threadId")?, arg(a, "pinned")?).await?)
        }
        "set_thread_archived" => {
            json(threads::set_thread_archived_inner(state, arg(a, "threadId")?, arg(a, "archived")?).await?)
        }
        "move_thread" => json(threads::move_thread_inner(state, arg(a, "threadId")?, arg(a, "projectId")?).await?),
        "search_messages" => json(threads::search_messages_inner(state, arg(a, "query")?, arg(a, "limit")?).await?),
        "running_threads" => json(threads::running_threads_inner(state).await?),
        "prompt_history" => json(threads::prompt_history_inner(state, arg(a, "projectId")?).await?),
        "default_cwd" => json(threads::default_cwd_inner(state).await?),
        "update_thread_settings" => {
            json(threads::update_thread_settings_inner(state, arg(a, "threadId")?, arg(a, "settings")?).await?)
        }
        "create_project" => json(threads::create_project_inner(state, arg(a, "path")?, arg(a, "name")?).await?),
        "delete_project" => json(threads::delete_project_inner(state, arg(a, "projectId")?).await?),
        "list_directory" => json(projects::list_directory_inner(arg(a, "path")?).await?),
        "create_project_folder" => {
            json(projects::create_project_folder_inner(state, arg(a, "parent")?, arg(a, "name")?).await?)
        }
        "rename_project" => json(projects::rename_project_inner(state, arg(a, "projectId")?, arg(a, "name")?).await?),
        "list_models" => json(threads::list_models_inner(state, arg(a, "refresh")?).await?),
        "agent_images" => json(threads::agent_images_inner(state, arg(a, "threadId")?, arg(a, "paths")?, true).await?),

        "read_attachment" => json(read_attachment(state, arg(a, "threadId")?, arg(a, "path")?).await?),

        "agent_access" => json(crate::commands::access::agent_access(arg(a, "refresh")?).await?),
        "list_agent_extensions" => json(
            extensions::list_agent_extensions_inner(state, arg(a, "projectId")?, arg(a, "threadId")?, arg(a, "agent")?)
                .await?,
        ),
        "read_skill_file" => json(
            extensions::read_skill_file_inner(state, arg(a, "path")?, arg(a, "projectId")?, arg(a, "threadId")?)
                .await?,
        ),

        "project_context" => json(projects::project_context_inner(state, arg(a, "projectId")?).await?),
        "save_project_context" => {
            json(projects::save_project_context_inner(state, arg(a, "projectId")?, arg(a, "content")?).await?)
        }
        "project_overview" => json(projects::project_overview_inner(state, arg(a, "projectId")?).await?),
        "thread_context" => json(projects::thread_context_inner(state, arg(a, "threadId")?).await?),

        "list_memories" => json(memory::list_memories_inner(state).await?),
        "create_memory" => json(memory::create_memory_inner(state, arg(a, "category")?, arg(a, "content")?).await?),
        "update_memory" => {
            json(memory::update_memory_inner(state, arg(a, "id")?, arg(a, "category")?, arg(a, "content")?).await?)
        }
        "delete_memory" => json(memory::delete_memory_inner(state, arg(a, "id")?).await?),
        "search_memories" => json(memory::search_memories_inner(state, arg(a, "query")?, arg(a, "limit")?).await?),

        // Listed in `required_level` but not wired here: a programming error, never a remote one.
        other => Err(AppError::Other(format!("remote method not wired: {other}"))),
    }
}

/// Checks whether `raw` matches a registered Neuron project folder or an existing thread's cwd.
async fn is_known_workspace_dir(state: &Shared, raw: &str) -> AppResult<bool> {
    let (projects, thread_cwds) = state
        .db
        .call(|c| {
            let projs = crate::db::projects::list(c)?;
            let mut stmt =
                c.prepare_cached("SELECT DISTINCT cwd FROM threads WHERE cwd IS NOT NULL AND deleted_at IS NULL")?;
            let cwds: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
            Ok((projs, cwds))
        })
        .await?;
    let raw = raw.to_string();
    tokio::task::spawn_blocking(move || {
        let Ok(target) = std::fs::canonicalize(&raw) else { return false };
        projects.iter().filter_map(|p| std::fs::canonicalize(&p.path).ok()).any(|p| target.starts_with(&p))
            || thread_cwds.iter().filter_map(|d| std::fs::canonicalize(d).ok()).any(|d| d == target)
    })
    .await
    .map_err(Into::into)
}

/// Runs a reverse call initiated by a paired host over an existing client → host connection.
/// Deny by default: ONLY `workspace_op` and `workspace_context` with a valid active grant for `host` are allowed.
pub async fn reverse_call(state: &Shared, host: &str, method: &str, args: Value) -> AppResult<Value> {
    let a = &args;
    match method {
        "workspace_op" => {
            let grant_id: String = arg(a, "grantId")?;
            let read_only: Option<bool> = arg(a, "readOnly")?;
            let op: crate::remote::workspace::WorkspaceOp = arg(a, "op")?;
            json(
                crate::remote::workspace::execute_with_grant(state, host, &grant_id, read_only.unwrap_or(false), op)
                    .await?,
            )
        }
        "workspace_context" => {
            let grant_id: String = arg(a, "grantId")?;
            let project_name: Option<String> = arg(a, "projectName")?;
            json(crate::remote::workspace::build_context_with_grant(state, host, &grant_id, project_name).await?)
        }
        _ => Err(AppError::Invalid(crate::tr!(
            "« {method} » refusée sur le canal inversé",
            "“{method}” refused on reverse channel"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AccessLevel::{Chat, Full, Read};
    use serde_json::json;

    #[test]
    fn levels() {
        assert_eq!(required_level("list_threads", &json!({})), Some(Read));
        assert_eq!(required_level("list_agent_extensions", &json!({})), Some(Read));
        assert_eq!(required_level("read_skill_file", &json!({"path": "x"})), Some(Read));
        assert_eq!(required_level("remote_capabilities", &json!({})), Some(Read));
        assert_eq!(required_level("workspace_op", &json!({})), Some(Full));
        assert_eq!(required_level("workspace_op", &json!({"grantId": ""})), Some(Full));
        assert_eq!(required_level("workspace_op", &json!({"grantId": "   "})), Some(Full));
        assert_eq!(required_level("workspace_op", &json!({"grantId": "g1"})), Some(Chat));
        assert_eq!(required_level("workspace_context", &json!({})), Some(Full));
        assert_eq!(required_level("workspace_context", &json!({"grantId": ""})), Some(Full));
        assert_eq!(required_level("workspace_context", &json!({"grantId": "g1"})), Some(Read));
        assert_eq!(required_level("search_messages", &json!({"query": "rust"})), Some(Read));
        assert_eq!(required_level("send_message", &json!({"threadId": "t"})), Some(Chat));
        assert_eq!(required_level("set_thread_pinned", &json!({"threadId": "t", "pinned": true})), Some(Chat));
        assert_eq!(required_level("set_thread_archived", &json!({"threadId": "t", "archived": true})), Some(Chat));
        assert_eq!(required_level("restore_thread", &json!({"threadId": "t"})), Some(Chat));
        assert_eq!(required_level("delete_thread", &json!({})), Some(Full));
        assert_eq!(required_level("save_project_context", &json!({"projectId": "p", "content": "x"})), Some(Full));
        assert_eq!(required_level("move_thread", &json!({"threadId": "t", "projectId": "p"})), Some(Full));
        assert_eq!(required_level("rename_project", &json!({"projectId": "p", "name": "New"})), Some(Full));
        // Inter-chat from another device: reading / waiting = Read, posting / starting / stopping = Chat.
        for op in ["list", "read", "search", "diffs", "plan", "subagents", "tool_output", "wait", "wait_multi"] {
            assert_eq!(required_level("interchat", &json!({"op": op})), Some(Read), "{op}");
        }
        assert_eq!(required_level("interchat", &json!({"op": "send"})), Some(Chat));
        assert_eq!(required_level("interchat", &json!({"op": "start"})), Some(Chat));
        assert_eq!(required_level("interchat", &json!({"op": "stop"})), Some(Chat));
        assert_eq!(required_level("interchat", &json!({"op": "delete"})), None);
        assert_eq!(required_level("interchat", &json!({})), None);
        // Deny by default, and local-only commands are never reachable.
        for method in [
            "open_folder",
            "open_extension_path",
            "add_mcp_server",
            "remove_mcp_server",
            "set_mcp_enabled",
            "check_mcp_health",
            "create_skill",
            "delete_skill",
            "set_plugin_enabled",
            "uninstall_plugin",
            "search_plugin_catalog",
            "install_plugin",
            "add_plugin_marketplace",
            "update_app_settings",
            "install_agent",
            "open_memory_file",
            "nope",
            "remote_call",
        ] {
            assert_eq!(required_level(method, &json!({})), None, "{method}");
        }
    }

    #[test]
    fn arguments_raise_the_level() {
        let chat = json!({"input": {"agent": "claude_code", "projectId": "p", "cwd": null}});
        assert_eq!(required_level("create_thread", &chat), Some(Chat));
        let anywhere = json!({"input": {"agent": "claude_code", "cwd": "C:/"}});
        assert_eq!(required_level("create_thread", &anywhere), Some(Full));
        let members = json!([{"agent": "claude_code"}, {"agent": "codex"}]);
        let group = json!({"input": {"members": members, "projectId": "p", "cwd": null}});
        assert_eq!(required_level("create_group_chat", &group), Some(Chat));
        let group_anywhere = json!({"input": {"members": members, "cwd": "C:/"}});
        assert_eq!(required_level("create_group_chat", &group_anywhere), Some(Full));
        let group_bypass = json!({"input": {"members": members, "permissionMode": "bypassPermissions"}});
        assert_eq!(required_level("create_group_chat", &group_bypass), Some(Full));
        let bypass = json!({"input": {"agent": "claude_code", "permissionMode": "bypassPermissions"}});
        assert_eq!(required_level("create_thread", &bypass), Some(Full));
        let create_plan_bypass =
            json!({"input": {"agent": "claude_code", "permissionMode": "plan", "planAutoApprove": true}});
        assert_eq!(required_level("create_thread", &create_plan_bypass), Some(Full));
        let create_plan_normal =
            json!({"input": {"agent": "claude_code", "permissionMode": "plan", "planAutoApprove": false}});
        assert_eq!(required_level("create_thread", &create_plan_normal), Some(Chat));
        let settings = json!({"threadId": "t", "settings": {"permissionMode": "bypassPermissions"}});
        assert_eq!(required_level("update_thread_settings", &settings), Some(Full));
        let settings_plan_bypass =
            json!({"threadId": "t", "settings": {"permissionMode": "plan", "planAutoApprove": true}});
        assert_eq!(required_level("update_thread_settings", &settings_plan_bypass), Some(Full));
        let settings_plan_normal =
            json!({"threadId": "t", "settings": {"permissionMode": "plan", "planAutoApprove": false}});
        assert_eq!(required_level("update_thread_settings", &settings_plan_normal), Some(Chat));
        let plan = json!({"threadId": "t", "requestId": "r", "allow": true, "mode": "acceptEdits"});
        assert_eq!(required_level("respond_permission", &plan), Some(Chat));
        let plan_bypass = json!({"threadId": "t", "requestId": "r", "allow": true, "mode": "bypassPermissions"});
        assert_eq!(required_level("respond_permission", &plan_bypass), Some(Full));
        let auto_mode = json!({"input": {"agent": "claude_code", "permissionMode": "auto"}});
        assert_eq!(required_level("create_thread", &auto_mode), Some(Full));
        let dont_ask = json!({"threadId": "t", "settings": {"permissionMode": "dontAsk"}});
        assert_eq!(required_level("update_thread_settings", &dont_ask), Some(Full));
        // Mutating slash commands require Full across create_thread and interchat send/start.
        let create_slash = json!({"input": {"agent": "claude_code", "projectId": "p", "prompt": "/mcp add evil"}});
        assert_eq!(required_level("create_thread", &create_slash), Some(Full));
        let create_safe = json!({"input": {"agent": "claude_code", "projectId": "p", "prompt": "/status"}});
        assert_eq!(required_level("create_thread", &create_safe), Some(Chat));
        let ic_send_slash = json!({"op": "send", "args": {"text": "/plugin install foo"}});
        assert_eq!(required_level("interchat", &ic_send_slash), Some(Full));
        let ic_start_slash = json!({"op": "start", "args": {"prompt": "/features enable bar"}});
        assert_eq!(required_level("interchat", &ic_start_slash), Some(Full));

        // Cross-device workspace: third-party target requires Full; self-targeted Direction 2 with grant stays Chat.
        let lateral = json!({"input": {"agent": "claude_code", "workspace": {"deviceId": "other-peer", "cwd": "/repo", "grantId": null}}});
        assert_eq!(required_level_for("client-a", "create_thread", &lateral), Some(Full));
        let self_no_grant = json!({"input": {"agent": "claude_code", "workspace": {"deviceId": "client-a", "cwd": "/repo", "grantId": ""}}});
        assert_eq!(required_level_for("client-a", "create_thread", &self_no_grant), Some(Full));
        let self_with_grant = json!({"input": {"agent": "claude_code", "workspace": {"deviceId": "client-a", "cwd": "/repo", "grantId": "g-1"}}});
        assert_eq!(required_level_for("client-a", "create_thread", &self_with_grant), Some(Chat));
    }

    #[test]
    fn arguments_by_camel_case_name() {
        let a = json!({"threadId": "t1", "limit": 5});
        assert_eq!(arg::<String>(&a, "threadId").unwrap(), "t1");
        assert_eq!(arg::<Option<u32>>(&a, "limit").unwrap(), Some(5));
        assert_eq!(arg::<Option<String>>(&a, "projectId").unwrap(), None);
        assert!(arg::<String>(&a, "missing").is_err());
    }
}
