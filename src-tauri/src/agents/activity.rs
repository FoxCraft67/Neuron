//! Maps a tool invocation to a granular thread status + short human detail
//! ("Édition de app.tsx", "npm run build"…). Shared by every adapter.

use serde_json::Value;

use crate::agents::events::ThreadStatus;

fn str_field<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| input.get(*k).and_then(Value::as_str)).filter(|s| !s.is_empty())
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn truncate(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        line.to_string()
    } else {
        format!("{}…", line.chars().take(max).collect::<String>())
    }
}

/// Returns the status and detail to show while `tool` runs with `input`.
pub fn tool_activity(tool: &str, input: &Value) -> (ThreadStatus, Option<String>) {
    let base = tool.rsplit("__").next().unwrap_or(tool);
    let base = base.rsplit('/').next().unwrap_or(base);
    let base = base.rsplit('.').next().unwrap_or(base);
    let lower = base.to_ascii_lowercase();
    let path = str_field(
        input,
        &["file_path", "path", "notebook_path", "Path", "TargetFile", "AbsolutePath", "DirectoryPath"],
    )
    .map(file_name);
    match lower.as_str() {
        "read" | "ls" | "notebookread" | "view_file" | "read_file" | "list_dir" | "view_code_item" => {
            (ThreadStatus::Reading, path)
        }
        "remote_read" => {
            let detail = path.or_else(|| {
                let paths = input.get("paths").and_then(Value::as_array)?;
                match paths.len() {
                    0 => None,
                    1 => paths[0].as_str().map(file_name),
                    n => Some(crate::tr!("{n} fichiers", "{n} files")),
                }
            });
            (ThreadStatus::Reading, detail)
        }
        "remote_git" => {
            let op = str_field(input, &["op"]).unwrap_or("status");
            let detail = match str_field(input, &["path"]) {
                Some(p) => format!("git {op} {}", file_name(p)),
                None => format!("git {op}"),
            };
            (ThreadStatus::Reading, Some(detail))
        }
        "glob" | "grep" | "grep_search" | "find_by_name" | "codebase_search" | "remote_search" => (
            ThreadStatus::Reading,
            str_field(input, &["pattern", "query", "Query", "Pattern", "SearchPath"]).map(|p| truncate(p, 48)),
        ),
        "webfetch" | "websearch" => {
            (ThreadStatus::Reading, str_field(input, &["url", "query"]).map(|p| truncate(p, 48)))
        }
        "edit"
        | "multiedit"
        | "write"
        | "notebookedit"
        | "apply_patch"
        | "write_file"
        | "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "edit_file"
        | "remote_write"
        | "remote_edit" => (ThreadStatus::Editing, path),
        "filechange" => (
            ThreadStatus::Editing,
            input
                .get("changes")
                .and_then(Value::as_array)
                .and_then(|c| c.first())
                .and_then(|c| str_field(c, &["path"]))
                .map(file_name),
        ),
        "bash" | "powershell" | "shell" | "exec" | "run_command" | "execute_command" | "remote_run" => (
            ThreadStatus::Running,
            str_field(input, &["command", "cmd", "CommandLine", "Command"]).map(|c| truncate(c, 60)),
        ),
        "task" | "agent" => (
            ThreadStatus::Running,
            str_field(input, &["description", "prompt"]).map(|d| {
                let d = truncate(d, 48);
                crate::tr!("Sous-agent : {d}", "Sub-agent: {d}")
            }),
        ),
        "invoke_subagent" => (
            ThreadStatus::Running,
            str_field(input, &["Role", "TypeName", "Prompt"]).map(|d| {
                let d = truncate(d, 48);
                crate::tr!("Sous-agent : {d}", "Sub-agent: {d}")
            }),
        ),
        "browser_subagent" => (
            ThreadStatus::Running,
            str_field(input, &["TaskName", "Task"]).map(|d| {
                let d = truncate(d, 48);
                crate::tr!("Navigateur : {d}", "Browser: {d}")
            }),
        ),
        "taskcreate" | "taskupdate" | "tasklist" | "taskget" | "update_steps" | "todo_list" => {
            (ThreadStatus::Thinking, None)
        }
        "neuron_memory" => {
            let action = str_field(input, &["action"]);
            let status = match action {
                Some("save" | "update" | "delete") => ThreadStatus::Editing,
                _ => ThreadStatus::Reading,
            };
            let detail = match action {
                Some("read") => str_field(input, &["category"])
                    .map(|c| crate::tr!("mémoire ({c})", "memory ({c})"))
                    .unwrap_or_else(|| crate::tr!("mémoire globale", "global memory")),
                Some("search") => str_field(input, &["query"])
                    .map(|q| {
                        let q = truncate(q, 48);
                        crate::tr!("mémoire : « {q} »", "memory: “{q}”")
                    })
                    .unwrap_or_else(|| crate::tr!("recherche mémoire", "memory search")),
                Some("save") => crate::tr!("enregistrement mémoire", "saving memory"),
                Some("update") => crate::tr!("mise à jour mémoire", "updating memory"),
                Some("delete") => crate::tr!("suppression mémoire", "deleting memory"),
                _ => crate::tr!("mémoire globale", "global memory"),
            };
            (status, Some(detail))
        }
        "neuron_project_context" => {
            let action = str_field(input, &["action"]);
            let status = match action {
                Some("write" | "update" | "patch" | "append") => ThreadStatus::Editing,
                _ => ThreadStatus::Reading,
            };
            let detail = match action {
                Some("read") => crate::tr!("lecture contexte projet", "reading project context"),
                Some("patch") => crate::tr!("édition contexte projet", "patching project context"),
                Some("append") => crate::tr!("ajout au contexte projet", "appending project context"),
                Some("write" | "update") => crate::tr!("mise à jour contexte projet", "updating project context"),
                _ => crate::tr!("contexte projet", "project context"),
            };
            (status, Some(detail))
        }
        "neuron_workspace" => {
            let detail = match str_field(input, &["action"]) {
                Some("projects") => crate::tr!("liste des projets", "projects list"),
                Some("active") => crate::tr!("chats actifs", "active chats"),
                Some("usage") => crate::tr!("consommation et quotas", "usage & quotas"),
                Some("overview") => str_field(input, &["project"])
                    .map(|p| {
                        let p = truncate(p, 48);
                        crate::tr!("aperçu : {p}", "overview: {p}")
                    })
                    .unwrap_or_else(|| crate::tr!("aperçu du projet", "project overview")),
                _ => crate::tr!("espace de travail", "workspace"),
            };
            (ThreadStatus::Reading, Some(detail))
        }
        "neuron_group" => {
            let title = str_field(input, &["title"]).map(|t| truncate(t, 48));
            let id = input.get("id").and_then(Value::as_u64);
            let detail = match (str_field(input, &["action"]), title, id) {
                (Some("post"), ..) => crate::tr!("message au groupe", "message to the group"),
                (Some("read"), ..) => crate::tr!("conversation du groupe", "group conversation"),
                (Some("add_task"), Some(t), _) => crate::tr!("nouvelle tâche : {t}", "new task: {t}"),
                (Some("claim"), Some(t), None) => crate::tr!("prend la tâche : {t}", "takes the task: {t}"),
                (Some("claim"), _, Some(n)) => crate::tr!("prend la tâche #{n}", "takes task #{n}"),
                (Some("complete"), _, Some(n)) => crate::tr!("termine la tâche #{n}", "completes task #{n}"),
                (Some("release"), _, Some(n)) => crate::tr!("rend la tâche #{n}", "gives back task #{n}"),
                _ => crate::tr!("tâches du groupe", "group tasks"),
            };
            (ThreadStatus::Reading, Some(detail))
        }
        "neuron_chats" => {
            let short_id = |id: &str| id.trim().trim_matches(['[', ']']).chars().take(8).collect::<String>();
            let mut detail = match str_field(input, &["action"]) {
                Some("list") => str_field(input, &["query", "project"])
                    .map(|q| {
                        let q = truncate(q, 48);
                        crate::tr!("chats : {q}", "chats: {q}")
                    })
                    .unwrap_or_else(|| crate::tr!("liste des chats", "chat list")),
                Some("read") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("chat {short}", "chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("un autre chat", "another chat")),
                Some("search") => str_field(input, &["query"])
                    .map(|q| {
                        let q = truncate(q, 48);
                        crate::tr!("chats : « {q} »", "chats: “{q}”")
                    })
                    .unwrap_or_else(|| crate::tr!("recherche dans les chats", "chat search")),
                Some("diffs") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("diffs du chat {short}", "diffs of chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("diffs d'un chat", "chat diffs")),
                Some("plan") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("plan du chat {short}", "plan of chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("plan d'un chat", "chat plan")),
                Some("subagents") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("sous-agents du chat {short}", "sub-agents of chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("sous-agents d'un chat", "chat sub-agents")),
                Some("tool_output") => str_field(input, &["toolId", "tool_id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("sortie outil {short}", "tool output {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("sortie d'outil", "tool output")),
                Some("devices") => crate::tr!("appareils appairés", "paired devices"),
                _ => crate::tr!("autres chats", "other chats"),
            };
            if let Some(dev) = str_field(input, &["device"]) {
                let dev = truncate(dev, 32);
                detail = crate::tr!("{detail} ({dev})", "{detail} ({dev})");
            }
            (ThreadStatus::Reading, Some(detail))
        }
        "neuron_chats_send" => {
            let short_id = |id: &str| id.trim().trim_matches(['[', ']']).chars().take(8).collect::<String>();
            let mut detail = match str_field(input, &["action"]) {
                Some("send") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("message au chat {short}", "message to chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("message à un autre chat", "message to another chat")),
                Some("start") => str_field(input, &["title", "agent"])
                    .map(|v| {
                        let v = truncate(v, 48);
                        crate::tr!("nouveau chat : {v}", "new chat: {v}")
                    })
                    .unwrap_or_else(|| crate::tr!("démarrage d'un chat", "starting a chat")),
                Some("stop") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("arrêt du chat {short}", "stopping chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("arrêt d'un chat", "stopping a chat")),
                Some("wait") => str_field(input, &["id"])
                    .map(|id| {
                        let short = short_id(id);
                        crate::tr!("attente du chat {short}", "waiting for chat {short}")
                    })
                    .or_else(|| {
                        let count = input.get("ids").and_then(Value::as_array)?.len();
                        (count > 0).then(|| crate::tr!("attente de {count} chats", "waiting for {count} chats"))
                    })
                    .unwrap_or_else(|| crate::tr!("attente d'un autre chat", "waiting for another chat")),
                _ => crate::tr!("message entre chats", "inter-chat message"),
            };
            if let Some(dev) = str_field(input, &["device"]) {
                let dev = truncate(dev, 32);
                detail = crate::tr!("{detail} ({dev})", "{detail} ({dev})");
            }
            (ThreadStatus::Running, Some(detail))
        }
        _ => (ThreadStatus::Running, Some(tool.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_common_tools() {
        assert_eq!(
            tool_activity("Edit", &json!({"file_path": "C:\\repo\\src\\app.tsx"})),
            (ThreadStatus::Editing, Some("app.tsx".into()))
        );
        assert_eq!(
            tool_activity("Read", &json!({"file_path": "/repo/lib.rs"})),
            (ThreadStatus::Reading, Some("lib.rs".into()))
        );
        assert_eq!(
            tool_activity("Bash", &json!({"command": "npm run build\nnpm test"})),
            (ThreadStatus::Running, Some("npm run build".into()))
        );
        assert_eq!(
            tool_activity("mcp__neuron__memory_read", &json!({})),
            (ThreadStatus::Running, Some("mcp__neuron__memory_read".into()))
        );
        assert_eq!(
            tool_activity("write_file", &json!({"Path": r"C:\w\hi.txt"})),
            (ThreadStatus::Editing, Some("hi.txt".into()))
        );
        assert_eq!(
            tool_activity("run_command", &json!({"CommandLine": "cargo test"})),
            (ThreadStatus::Running, Some("cargo test".into()))
        );
        assert_eq!(
            tool_activity("FileChange", &json!({"changes": [{"path": "src/a.rs", "kind": "update"}]})),
            (ThreadStatus::Editing, Some("a.rs".into()))
        );
        assert_eq!(
            tool_activity("mcp__neuron__neuron_chats", &json!({"action": "list"})),
            (ThreadStatus::Reading, Some("liste des chats".into()))
        );
        assert_eq!(
            tool_activity("mcp__neuron__neuron_chats", &json!({"action": "read", "id": "a1b2c3d4-9999"})),
            (ThreadStatus::Reading, Some("chat a1b2c3d4".into()))
        );
        assert_eq!(
            tool_activity("mcp__neuron__neuron_chats", &json!({"action": "search", "query": "deploy"})),
            (ThreadStatus::Reading, Some("chats : « deploy »".into()))
        );
        assert_eq!(
            tool_activity("mcp__neuron__neuron_chats_send", &json!({"action": "send", "id": "a1b2c3d4-9999"})),
            (ThreadStatus::Running, Some("message au chat a1b2c3d4".into()))
        );
        assert_eq!(
            tool_activity(
                "mcp__neuron__neuron_chats_send",
                &json!({"action": "start", "title": "Audit", "agent": "codex"})
            ),
            (ThreadStatus::Running, Some("nouveau chat : Audit".into()))
        );
        assert_eq!(
            tool_activity("mcp__neuron__neuron_chats_send", &json!({"action": "wait", "id": "a1b2c3d4-9999"})),
            (ThreadStatus::Running, Some("attente du chat a1b2c3d4".into()))
        );
        assert_eq!(
            tool_activity("invoke_subagent", &json!({"Role": "Rust Backend Auditor", "TypeName": "research"})),
            (ThreadStatus::Running, Some("Sous-agent : Rust Backend Auditor".into()))
        );
        assert_eq!(
            tool_activity("browser_subagent", &json!({"TaskName": "Verify UI layout"})),
            (ThreadStatus::Running, Some("Navigateur : Verify UI layout".into()))
        );
    }
}
