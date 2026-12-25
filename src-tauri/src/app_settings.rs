//! User settings (Paramètres), stored as one JSON document in `settings` (`app.settings`).
//! Unknown/missing fields fall back to defaults, so adding a setting never breaks an existing install.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::settings;
use crate::error::{AppError, AppResult};

const KEY: &str = "app.settings";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AppSettings {
    /// Interface language. `None` until the first launch resolves it (installer choice, else the system's).
    pub language: Option<crate::i18n::Language>,
    /// Agent processes idle for this long are stopped (resumed transparently on the next message). 0 = never.
    pub idle_shutdown_minutes: u32,
    pub notifications: NotificationSettings,
    pub context: ContextSettings,
    /// User-defined CLIs usable as the "Generic" agent (each one appears as a model).
    pub generic_clis: Vec<GenericCliProfile>,
    pub background: BackgroundSettings,
    pub quick_launcher: QuickLauncherSettings,
    pub updates: UpdateSettings,
    pub inter_chat: InterChatSettings,
    pub group_chat: GroupChatSettings,
    pub appearance: AppearanceSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: None,
            idle_shutdown_minutes: 15,
            notifications: NotificationSettings::default(),
            context: ContextSettings::default(),
            generic_clis: Vec::new(),
            background: BackgroundSettings::default(),
            quick_launcher: QuickLauncherSettings::default(),
            updates: UpdateSettings::default(),
            inter_chat: InterChatSettings::default(),
            group_chat: GroupChatSettings::default(),
            appearance: AppearanceSettings::default(),
        }
    }
}

/// Look of the interface (the layout never changes, only the surfaces).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AppearanceSettings {
    pub theme: Theme,
    /// Glass theme: the user's image as the backdrop (refracted by the glass) instead of what is behind the window.
    pub use_wallpaper: bool,
    /// The user's image, copied into `<data_dir>/wallpapers/` (`import_wallpaper`).
    pub wallpaper: Option<String>,
    /// Glass theme without image (Windows): see the windows behind sharp, without Windows' blur (Acrylic).
    pub see_through: bool,
}

/// What the main window shows behind a transparent page (glass theme).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum WindowBackdropMode {
    /// Opaque window: the page paints its own background.
    None,
    /// What is behind the window, blurred by Windows 11 (Acrylic).
    Blur,
    /// What is behind the window, as is.
    Clear,
}

impl AppearanceSettings {
    /// The glass shows the user's image (chosen, and there is one).
    pub fn shows_wallpaper(&self) -> bool {
        self.use_wallpaper && self.wallpaper.as_deref().is_some_and(|p| !p.trim().is_empty())
    }
}

/// Folder of the user's wallpaper (served by the asset protocol).
pub fn wallpapers_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("wallpapers")
}

/// Interface theme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Theme {
    /// Flat dark shadcn surfaces.
    #[default]
    Default,
    /// « Verre liquide »: clear glass panes; on Windows 11 the window shows what is behind it, blurred by Windows
    /// (Acrylic).
    Glass,
}

/// A theme this version doesn't know (written by a newer one) falls back to `Default` instead of resetting the whole
/// settings document.
impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(de)?.as_str() {
            Some("glass") => Theme::Glass,
            _ => Theme::Default,
        })
    }
}

/// New versions of Neuron (see `crate::update`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct UpdateSettings {
    /// Look for a new version at startup and every 12 h (GitHub), and announce it once.
    pub auto_check: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { auto_check: true }
    }
}

/// Neuron keeps running without its window (system tray).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct BackgroundSettings {
    /// Closing the window hides it in the system tray; « Quitter » from the tray menu really quits.
    pub close_to_tray: bool,
    /// Start with Windows, straight into the tray.
    pub launch_at_login: bool,
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self { close_to_tray: true, launch_at_login: false }
    }
}

/// System-wide shortcut opening the quick prompt window (works from any app, Neuron hidden or not).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct QuickLauncherSettings {
    pub enabled: bool,
    /// e.g. `Ctrl+Shift+Space` (modifiers + a key code: `KeyK`, `Space`, `F1`…).
    pub shortcut: String,
}

pub const DEFAULT_QUICK_SHORTCUT: &str = "Ctrl+Shift+Space";

impl Default for QuickLauncherSettings {
    fn default() -> Self {
        Self { enabled: true, shortcut: DEFAULT_QUICK_SHORTCUT.into() }
    }
}

/// Native notifications, only shown while the Neuron window is not focused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct NotificationSettings {
    pub enabled: bool,
    /// An agent asks for a permission.
    pub on_permission: bool,
    /// A turn finished.
    pub on_finished: bool,
    pub on_error: bool,
    /// Also notify for chats running on other connected devices.
    pub remote_devices: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self { enabled: true, on_permission: true, on_finished: true, on_error: true, remote_devices: false }
    }
}

/// What goes into the context injected at the start of a new chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ContextSettings {
    pub inject_memory: bool,
    pub git_snapshot: bool,
    pub recent_files: bool,
}

impl Default for ContextSettings {
    fn default() -> Self {
        Self { inject_memory: true, git_snapshot: true, recent_files: true }
    }
}

/// What agents may do with the user's other Neuron chats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum InterChatMode {
    Off,
    #[default]
    Read,
    Send,
}

/// Which chats agents can see via `neuron_chats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum InterChatScope {
    #[default]
    All,
    Project,
}

/// Inter-chat access settings (MCP `neuron_chats` tool).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct InterChatSettings {
    /// What agents may do with the user's other chats.
    pub mode: InterChatMode,
    /// Which chats they see.
    pub scope: InterChatScope,
    /// Codex can't ask for approval in Neuron: let it send without asking (phase C).
    pub auto_send_cli: bool,
}

impl Default for InterChatSettings {
    fn default() -> Self {
        Self { mode: InterChatMode::Read, scope: InterChatScope::All, auto_send_cli: false }
    }
}

/// Group chats (several agents in one conversation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct GroupChatSettings {
    /// Turns each agent may take after a message of the user before the group pauses (0: no limit).
    pub max_turns: u32,
}

/// Bounds of [`GroupChatSettings::max_turns`].
pub const GROUP_TURNS: std::ops::RangeInclusive<u32> = 0..=200;

impl Default for GroupChatSettings {
    fn default() -> Self {
        Self { max_turns: 6 }
    }
}

/// A command-line tool driven as an agent: one process per message, output streamed as text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct GenericCliProfile {
    /// Stable id (stored as the chat's model).
    pub id: String,
    pub name: String,
    /// Executable (in PATH or absolute).
    pub command: String,
    /// Arguments; `{prompt}` is replaced by the message. Without it, the message is written to stdin.
    pub args: Vec<String>,
    /// Run in a pseudo-terminal (for tools that refuse to work without a TTY). ANSI codes are stripped.
    pub pty: bool,
}

impl Default for GenericCliProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            command: String::new(),
            args: vec!["{prompt}".into()],
            pty: false,
        }
    }
}

pub const PROMPT_PLACEHOLDER: &str = "{prompt}";

pub fn load(conn: &Connection) -> AppResult<AppSettings> {
    Ok(settings::get(conn, KEY)?.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default())
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Validate + normalize, then store. Returns what was stored.
pub fn save(conn: &Connection, mut next: AppSettings) -> AppResult<AppSettings> {
    next.idle_shutdown_minutes = next.idle_shutdown_minutes.min(24 * 60);
    next.group_chat.max_turns = next.group_chat.max_turns.clamp(*GROUP_TURNS.start(), *GROUP_TURNS.end());
    let mut seen = std::collections::HashSet::new();
    for p in &mut next.generic_clis {
        p.name = p.name.trim().to_string();
        p.command = p.command.trim().to_string();
        p.args.retain(|a| !a.is_empty());
        if p.name.is_empty() || p.command.is_empty() {
            return Err(AppError::Invalid(crate::tr!(
                "chaque CLI générique a besoin d'un nom et d'une commande",
                "each generic CLI needs a name and a command"
            )));
        }
        if p.id.trim().is_empty() {
            p.id = slug(&p.name);
        }
        p.id = slug(&p.id);
        if p.id.is_empty() {
            p.id = format!("cli-{}", seen.len() + 1);
        }
        let base = p.id.clone();
        let mut n = 2;
        while !seen.insert(p.id.clone()) {
            p.id = format!("{base}-{n}");
            n += 1;
        }
    }
    if !next.appearance.shows_wallpaper() {
        next.appearance.use_wallpaper = false;
    }
    next.quick_launcher.shortcut = next.quick_launcher.shortcut.trim().to_string();
    if next.quick_launcher.shortcut.is_empty() {
        next.quick_launcher.shortcut = DEFAULT_QUICK_SHORTCUT.into();
    }
    settings::set(conn, KEY, &serde_json::to_value(&next)?)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn theme_parses_and_unknown_falls_back() {
        let s: AppSettings = serde_json::from_value(serde_json::json!({ "appearance": { "theme": "glass" } })).unwrap();
        assert_eq!(s.appearance.theme, Theme::Glass);
        let s: AppSettings =
            serde_json::from_value(serde_json::json!({ "idleShutdownMinutes": 7, "appearance": { "theme": "neon" } }))
                .unwrap();
        assert_eq!(s.appearance.theme, Theme::Default);
        assert_eq!(s.idle_shutdown_minutes, 7);
        assert_eq!(serde_json::to_value(Theme::Glass).unwrap(), serde_json::json!("glass"));
    }

    #[tokio::test]
    async fn wallpaper_needs_an_image() {
        let db = Db::open_in_memory().unwrap();
        let mut next = AppSettings::default();
        next.appearance.use_wallpaper = true;
        let stored = db.call(move |c| save(c, next)).await.unwrap();
        assert!(!stored.appearance.use_wallpaper);
        let mut next = AppSettings::default();
        next.appearance.use_wallpaper = true;
        next.appearance.wallpaper = Some("C:/data/wallpapers/custom-1.png".into());
        let stored = db.call(move |c| save(c, next)).await.unwrap();
        assert!(stored.appearance.shows_wallpaper());
    }

    #[tokio::test]
    async fn defaults_roundtrip_and_validation() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            assert_eq!(load(c)?, AppSettings::default());
            assert!(!AppSettings::default().notifications.remote_devices);
            // Partial/old documents fill the gaps with defaults.
            settings::set(c, KEY, &serde_json::json!({ "idleShutdownMinutes": 5 }))?;
            let s = load(c)?;
            assert_eq!(s.idle_shutdown_minutes, 5);
            assert!(s.notifications.enabled && !s.notifications.remote_devices && s.context.inject_memory);

            // Legacy notification settings without `remoteDevices` keep remote notifications off by default.
            settings::set(
                c,
                KEY,
                &serde_json::json!({
                    "notifications": { "enabled": true, "onPermission": true, "onFinished": true, "onError": true }
                }),
            )?;
            let legacy = load(c)?;
            assert!(legacy.notifications.enabled);
            assert!(!legacy.notifications.remote_devices);
            // Old settings without `interChat` load with the defaults.
            assert_eq!(legacy.inter_chat, InterChatSettings::default());
            assert_eq!(legacy.inter_chat.mode, InterChatMode::Read);
            assert_eq!(legacy.inter_chat.scope, InterChatScope::All);
            assert!(!legacy.inter_chat.auto_send_cli);
            assert_eq!(serde_json::to_value(InterChatMode::Off)?, serde_json::json!("off"));
            assert_eq!(serde_json::to_value(InterChatMode::Read)?, serde_json::json!("read"));
            assert_eq!(serde_json::to_value(InterChatMode::Send)?, serde_json::json!("send"));
            assert_eq!(serde_json::to_value(InterChatScope::All)?, serde_json::json!("all"));
            assert_eq!(serde_json::to_value(InterChatScope::Project)?, serde_json::json!("project"));

            let mut next = s.clone();
            next.generic_clis = vec![
                GenericCliProfile { name: "Ollama Llama".into(), command: "ollama".into(), ..Default::default() },
                GenericCliProfile { name: "Ollama Llama".into(), command: " ollama ".into(), ..Default::default() },
            ];
            let saved = save(c, next)?;
            assert_eq!(saved.generic_clis[0].id, "ollama-llama");
            assert_eq!(saved.generic_clis[1].id, "ollama-llama-2");
            assert_eq!(saved.generic_clis[1].command, "ollama");
            assert_eq!(load(c)?, saved);

            let mut bad = saved.clone();
            bad.generic_clis[0].command = "  ".into();
            assert!(save(c, bad).is_err());
            Ok(())
        })
        .await
        .unwrap();
    }
}
