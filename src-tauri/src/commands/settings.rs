//! Paramètres: read/update the app settings, test a generic CLI, idle-shutdown reaper.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, State};
use ts_rs::TS;

use crate::app_settings::{self, AppSettings, GenericCliProfile};
use crate::error::{AppError, AppResult};
use crate::state::Shared;

#[tauri::command]
pub async fn get_app_settings(state: State<'_, Shared>) -> AppResult<AppSettings> {
    state.db.call(|c| app_settings::load(c)).await
}

/// Saves the settings and applies their desktop part (tray behaviour, global shortcut, start with Windows).
/// A shortcut that can't be registered (invalid, or taken by another app) leaves the previous settings in place.
#[tauri::command]
pub async fn update_app_settings(
    app: AppHandle,
    state: State<'_, Shared>,
    settings: AppSettings,
) -> AppResult<AppSettings> {
    let previous = state.db.call(|c| app_settings::load(c)).await?;
    let stored = state.db.call(move |c| app_settings::save(c, settings)).await?;
    if stored.language != previous.language {
        crate::i18n::set(stored.language.unwrap_or(crate::i18n::Language::En));
        // Texts Neuron writes itself follow: tray menu, `memory.md` headings.
        crate::desktop::refresh_tray_menu(&app);
        crate::agents::catalog::invalidate();
        let file = state.paths.memory_file.clone();
        if let Err(err) = state.db.call(move |c| crate::memory::export(c, &file)).await {
            tracing::warn!(%err, "memory.md not rewritten in the new language");
        }
    }
    let problems = crate::desktop::apply(&app, &stored);
    if problems.is_empty() {
        return Ok(stored);
    }
    let restore = previous.clone();
    state.db.call(move |c| app_settings::save(c, restore)).await?;
    crate::desktop::apply(&app, &previous);
    Err(AppError::Invalid(problems.join(" · ")))
}

/// What the main window can show behind the page (glass theme), and shows now — applied with the settings.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WindowBackdrop {
    /// Windows' blur of what is behind (Windows 11 22H2+).
    pub blur: bool,
    /// See-through window (Windows).
    pub clear: bool,
    /// Shown now: anything but `none` = the page keeps its background transparent.
    pub mode: app_settings::WindowBackdropMode,
}

#[tauri::command]
pub async fn window_backdrop(app: AppHandle) -> AppResult<WindowBackdrop> {
    Ok(WindowBackdrop {
        blur: crate::desktop::system_backdrop_supported(),
        clear: crate::desktop::see_through_supported(),
        mode: crate::desktop::backdrop_mode(&app),
    })
}

/// Largest image accepted as a wallpaper.
const MAX_WALLPAPER_BYTES: u64 = 40 * 1024 * 1024;
const WALLPAPER_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "webp", "gif", "avif", "bmp"];

/// Copies the user's image into `<data_dir>/wallpapers/` (served by the asset protocol) and returns the copy's path,
/// to store in `appearance.wallpaper`. The previous image is removed.
#[tauri::command]
pub async fn import_wallpaper(state: State<'_, Shared>, path: String) -> AppResult<String> {
    let source = std::path::PathBuf::from(&path);
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| WALLPAPER_EXTENSIONS.contains(&e.as_str()))
        .ok_or_else(|| {
            AppError::Invalid(crate::tr!("format d'image non pris en charge", "unsupported image format"))
        })?;
    let meta = tokio::fs::metadata(&source).await?;
    if !meta.is_file() || meta.len() > MAX_WALLPAPER_BYTES {
        return Err(AppError::Invalid(crate::tr!("image trop lourde (40 Mo max)", "image too large (40 MB max)")));
    }
    let dir = app_settings::wallpapers_dir(&state.paths.data_dir);
    tokio::fs::create_dir_all(&dir).await?;
    let mut entries = tokio::fs::read_dir(&dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_name().to_string_lossy().starts_with("custom-") {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
    let target = dir.join(format!("custom-{}.{ext}", uuid::Uuid::new_v4()));
    tokio::fs::copy(&source, &target).await?;
    Ok(target.to_string_lossy().into_owned())
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GenericCliTest {
    pub ok: bool,
    /// Output (truncated) or error message.
    pub output: String,
    #[ts(type = "number")]
    pub duration_ms: i64,
}

/// Run the profile once with a tiny prompt (in the user's home directory).
#[tauri::command]
pub async fn test_generic_cli(profile: GenericCliProfile) -> AppResult<GenericCliTest> {
    let cwd = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
    let started = std::time::Instant::now();
    let result = crate::agents::generic::test_profile(profile, cwd).await;
    let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    Ok(match result {
        Ok(out) => GenericCliTest { ok: true, output: out.chars().take(2000).collect(), duration_ms },
        Err(err) => GenericCliTest { ok: false, output: err.to_string(), duration_ms },
    })
}

/// Every minute, stop agent processes idle longer than `idleShutdownMinutes` (0 = never).
pub fn spawn_idle_reaper(state: &Shared) {
    let state = Arc::clone(state);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let minutes = match state.db.call(|c| app_settings::load(c)).await {
                Ok(s) => s.idle_shutdown_minutes,
                Err(_) => continue,
            };
            if minutes > 0 {
                state.agents.reap_idle(Duration::from_secs(u64::from(minutes) * 60));
            }
        }
    });
}
