//! Runtime engine of the webview, and the known WebKitGTK bugs Neuron works around.
//!
//! WebKitGTK 2.54.0 and 2.54.1 (GTK 3 port) crash the whole app when the page pastes while the clipboard is empty
//! or its owner just went away (frequent on Wayland once the source app is closed): `Clipboard::formats()` turns
//! GTK's « no targets » answer (`atoms = NULL`, `n_atoms = -1`) into a huge span and reads through NULL. Fixed in
//! 2.54.2 (« REGRESSION(308123@main): [GTK] Crash in Clipboard::formats() when pasting with an empty clipboard »).
//! On those versions the page never pastes by itself: [`crate::clipboard`] reads the clipboard through GTK instead.

use serde::Serialize;
use ts_rs::TS;

/// Version of the webview engine loaded by this process: WebKitGTK on Linux, WebView2 on Windows.
pub fn runtime_version() -> Option<String> {
    tauri::webview_version().ok()
}

/// `2.54.1` → `(2, 54, 1)` (anything after the third number is ignored).
fn parse(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.trim().split('.').map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// WebKitGTK versions where pasting with an empty clipboard crashes the app.
pub fn has_paste_crash(version: &str) -> bool {
    matches!(parse(version), Some((2, 54, 0 | 1)))
}

/// Whether the page must leave pasting to [`crate::clipboard`]. `NEURON_PASTE_GUARD=0|1` forces it (tests).
pub fn paste_guard_enabled() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    match std::env::var("NEURON_PASTE_GUARD").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => runtime_version().is_some_and(|v| has_paste_crash(&v)),
    }
}

/// How to update the system packages, from `ID` / `ID_LIKE` of `/etc/os-release`.
fn upgrade_command(os_release: &str) -> Option<&'static str> {
    let field = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| v.trim_matches('"').to_ascii_lowercase())
            .unwrap_or_default()
    };
    let ids = format!("{} {}", field("ID="), field("ID_LIKE="));
    let has = |name: &str| ids.split_whitespace().any(|id| id == name);
    if has("arch") {
        Some("sudo pacman -Syu")
    } else if has("debian") || has("ubuntu") {
        Some("sudo apt update && sudo apt upgrade")
    } else if has("fedora") || has("rhel") {
        Some("sudo dnf upgrade --refresh")
    } else {
        None
    }
}

/// The webview engine as shown in Settings and `neuron status`.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WebviewInfo {
    /// `WebKitGTK` or `WebView2`.
    pub engine: String,
    pub version: Option<String>,
    /// Known crash when pasting with an empty clipboard (WebKitGTK 2.54.0 / 2.54.1).
    pub paste_crash: bool,
    /// The page leaves pasting to the backend (see [`crate::clipboard`]).
    pub paste_guard: bool,
    /// Command updating the system packages, when the distribution is known.
    pub upgrade_hint: Option<String>,
}

pub fn info() -> WebviewInfo {
    let version = runtime_version();
    let paste_crash = cfg!(target_os = "linux") && version.as_deref().is_some_and(has_paste_crash);
    let upgrade_hint = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/etc/os-release").ok().and_then(|s| upgrade_command(&s)).map(str::to_string)
    } else {
        None
    };
    WebviewInfo {
        engine: if cfg!(windows) { "WebView2" } else { "WebKitGTK" }.into(),
        version,
        paste_crash,
        paste_guard: paste_guard_enabled(),
        upgrade_hint,
    }
}

/// Warning shown by `neuron status` and in the log, or `None` when the engine has no known crash.
pub fn crash_warning(version: &str, upgrade_hint: Option<&str>) -> Option<String> {
    if !has_paste_crash(version) {
        return None;
    }
    let hint = upgrade_hint.unwrap_or("");
    Some(crate::tr!(
        "WebKitGTK {version} peut faire planter Neuron quand on colle avec un presse-papiers vide (corrigé en 2.54.2). Mets le système à jour puis redémarre Neuron. {hint}",
        "WebKitGTK {version} can crash Neuron when pasting with an empty clipboard (fixed in 2.54.2). Update the system, then restart Neuron. {hint}"
    ).trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affected_versions() {
        for (version, crash) in [
            ("2.54.0", true),
            ("2.54.1", true),
            ("2.54.2", false),
            ("2.54.3", false),
            ("2.52.3", false),
            ("2.56.0", false),
            ("2.54", false),
            ("", false),
            ("garbage", false),
        ] {
            assert_eq!(has_paste_crash(version), crash, "{version}");
        }
    }

    #[test]
    fn upgrade_commands() {
        assert_eq!(upgrade_command("NAME=\"Arch Linux\"\nID=arch\n"), Some("sudo pacman -Syu"));
        assert_eq!(upgrade_command("ID=endeavouros\nID_LIKE=arch\n"), Some("sudo pacman -Syu"));
        assert_eq!(
            upgrade_command("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Some("sudo apt update && sudo apt upgrade")
        );
        assert_eq!(upgrade_command("ID=fedora\n"), Some("sudo dnf upgrade --refresh"));
        assert_eq!(upgrade_command("ID=nixos\n"), None);
    }

    #[test]
    fn warning_only_on_affected_versions() {
        assert!(crash_warning("2.54.1", Some("sudo pacman -Syu")).is_some_and(|w| w.contains("2.54.1")));
        assert!(crash_warning("2.54.3", None).is_none());
    }
}
