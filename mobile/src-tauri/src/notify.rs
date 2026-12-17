//! Events to the webview, and notifications while the app is in the background (v1: as long as Android keeps the
//! process alive; v2 will add push through ntfy / UnifiedPush). Decided here rather than in the webview, whose
//! scripts may be paused in the background.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use neuron_lib::events::{AGENT_EVENT_CHANNEL, EventSink};
use neuron_lib::remote::REMOTE_EVENT_CHANNEL;
use serde_json::Value;
use tauri::{AppHandle, Emitter, WindowEvent};
use tauri_plugin_notification::NotificationExt;

/// The app is on screen (its window has the focus).
static FOREGROUND: AtomicBool = AtomicBool::new(true);

pub fn on_window_event(_window: &tauri::Window, event: &WindowEvent) {
    if let WindowEvent::Focused(focused) = event {
        FOREGROUND.store(*focused, Ordering::Relaxed);
    }
}

/// What a chat's new status asks of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attention {
    Approval,
    Done,
    Error,
}

/// `ThreadStatusChanged` of a host's agent event (`RemoteEventPayload`) → `(thread id, attention)`.
fn attention(payload: &Value) -> Option<(String, Attention)> {
    if payload.get("channel").and_then(Value::as_str) != Some(AGENT_EVENT_CHANNEL) {
        return None;
    }
    let envelope = payload.get("payload")?;
    let event = envelope.get("event")?;
    if event.get("kind").and_then(Value::as_str) != Some("ThreadStatusChanged") {
        return None;
    }
    let attention = match event.get("status").and_then(Value::as_str)? {
        "awaiting_approval" => Attention::Approval,
        "done" => Attention::Done,
        "error" => Attention::Error,
        _ => return None,
    };
    Some((envelope.get("threadId")?.as_str()?.to_string(), attention))
}

/// Event sink of the phone app: everything goes to the webview (it has a single window).
pub struct MobileSink {
    app: AppHandle,
    /// Last attention notified per chat: one notification per change, not per repeated status.
    notified: Mutex<HashMap<String, Attention>>,
}

impl MobileSink {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            notified: Mutex::new(HashMap::new()),
        }
    }

    fn notify(&self, payload: &Value) {
        let Some((thread, attention)) = attention(payload) else {
            // Only clear dedup when the chat actually resumes active work (never on trailing metadata events
            // like TurnSummary, TokenUsageUpdate, ContextUsage, SubagentUpdate, or MessageDelta).
            let kind = payload
                .pointer("/payload/event/kind")
                .and_then(Value::as_str);
            let status = payload
                .pointer("/payload/event/status")
                .and_then(Value::as_str);
            let resumed = kind == Some("UserMessage")
                || (kind == Some("ThreadStatusChanged")
                    && matches!(
                        status,
                        Some("starting" | "thinking" | "reading" | "editing" | "running")
                    ));
            if resumed
                && let Some(thread) = payload.pointer("/payload/threadId").and_then(Value::as_str)
            {
                self.notified
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(thread);
            }
            return;
        };
        let first = self
            .notified
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread, attention)
            != Some(attention);
        if !first || FOREGROUND.load(Ordering::Relaxed) {
            return;
        }
        let body = match attention {
            Attention::Approval => neuron_lib::tr!(
                "Un chat attend votre accord.",
                "A chat is waiting for your approval."
            ),
            Attention::Done => neuron_lib::tr!("Un chat a terminé.", "A chat is done."),
            Attention::Error => neuron_lib::tr!(
                "Un chat s'est arrêté sur une erreur.",
                "A chat stopped on an error."
            ),
        };
        if let Err(err) = self
            .app
            .notification()
            .builder()
            .title("Neuron")
            .body(body)
            .show()
        {
            tracing::warn!(%err, "notification not shown");
        }
    }
}

impl EventSink for MobileSink {
    fn emit_value(&self, channel: &str, payload: Value) {
        self.emit_local(channel, payload);
    }

    fn emit_local(&self, channel: &str, payload: Value) {
        if channel == REMOTE_EVENT_CHANNEL {
            self.notify(&payload);
        }
        if let Err(err) = self.app.emit(channel, payload) {
            tracing::warn!(%err, channel, "emit failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(thread: &str, status: &str) -> Value {
        json!({
            "device": "host",
            "channel": AGENT_EVENT_CHANNEL,
            "payload": { "threadId": thread, "ts": 1, "event": { "kind": "ThreadStatusChanged", "status": status, "detail": null } }
        })
    }

    #[test]
    fn attention_of_status_changes() {
        assert_eq!(
            attention(&status("t1", "awaiting_approval")),
            Some(("t1".into(), Attention::Approval))
        );
        assert_eq!(
            attention(&status("t1", "done")),
            Some(("t1".into(), Attention::Done))
        );
        assert_eq!(
            attention(&status("t1", "error")),
            Some(("t1".into(), Attention::Error))
        );
        assert_eq!(attention(&status("t1", "thinking")), None);
        assert_eq!(
            attention(&json!({ "channel": "memory://changed", "payload": {} })),
            None
        );
    }
}
