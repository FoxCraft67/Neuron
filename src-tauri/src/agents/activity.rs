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
        "read" | "ls" | "notebookread" | "view_file" | "read_file" | "list_dir" | "view_code_item" | "remote_read" => {
            (ThreadStatus::Reading, path)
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
        "taskcreate" | "taskupdate" | "tasklist" | "taskget" | "update_steps" | "todo_list" => {
            (ThreadStatus::Thinking, None)
        }
        "neuron_chats" => {
            let detail = match str_field(input, &["action"]) {
                Some("list") => str_field(input, &["query", "project"])
                    .map(|q| {
                        let q = truncate(q, 48);
                        crate::tr!("chats : {q}", "chats: {q}")
                    })
                    .unwrap_or_else(|| crate::tr!("liste des chats", "chat list")),
                Some("read") => str_field(input, &["id"])
                    .map(|id| {
                        let short: String = id.trim().trim_matches(['[', ']']).chars().take(8).collect();
                        crate::tr!("chat {short}", "chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("un autre chat", "another chat")),
                Some("search") => str_field(input, &["query"])
                    .map(|q| {
                        let q = truncate(q, 48);
                        crate::tr!("chats : « {q} »", "chats: “{q}”")
                    })
                    .unwrap_or_else(|| crate::tr!("recherche dans les chats", "chat search")),
                _ => crate::tr!("autres chats", "other chats"),
            };
            (ThreadStatus::Reading, Some(detail))
        }
        "neuron_chats_send" => {
            let detail = match str_field(input, &["action"]) {
                Some("send") => str_field(input, &["id"])
                    .map(|id| {
                        let short: String = id.trim().trim_matches(['[', ']']).chars().take(8).collect();
                        crate::tr!("message au chat {short}", "message to chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("message à un autre chat", "message to another chat")),
                Some("start") => str_field(input, &["title", "agent"])
                    .map(|v| {
                        let v = truncate(v, 48);
                        crate::tr!("nouveau chat : {v}", "new chat: {v}")
                    })
                    .unwrap_or_else(|| crate::tr!("démarrage d'un chat", "starting a chat")),
                Some("wait") => str_field(input, &["id"])
                    .map(|id| {
                        let short: String = id.trim().trim_matches(['[', ']']).chars().take(8).collect();
                        crate::tr!("attente du chat {short}", "waiting for chat {short}")
                    })
                    .unwrap_or_else(|| crate::tr!("attente d'un autre chat", "waiting for another chat")),
                _ => crate::tr!("message entre chats", "inter-chat message"),
            };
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
    }
}
