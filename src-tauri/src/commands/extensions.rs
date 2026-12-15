//! Tauri commands for inspecting agent MCP servers and skills (read-only Lot 1).

use std::path::PathBuf;

use tauri::State;

use crate::agents::events::AgentKind;
use crate::agents::extensions::catalog::{self, CatalogPage, CatalogQuery, InstallPluginInput, MarketplaceEntry};
use crate::agents::extensions::manage::{self, AddMcpServerInput, CreateSkillInput, McpHealthResult};
use crate::agents::extensions::{self, AgentExtensionsSnapshot, ExtensionScope, SkillDocument, plugins};
use crate::db::{projects, threads};
use crate::error::{AppError, AppResult};
use crate::state::{AppState, Shared};

async fn resolve_cwd(
    state: &AppState,
    project_id: Option<String>,
    thread_id: Option<String>,
) -> AppResult<Option<PathBuf>> {
    if let Some(pid) = project_id.filter(|s| !s.trim().is_empty()) {
        let id = pid.clone();
        let proj = state
            .db
            .call(move |c| projects::get(c, &id))
            .await?
            .ok_or_else(|| AppError::NotFound(crate::tr!("projet {pid}", "project {pid}")))?;
        return Ok(Some(PathBuf::from(proj.path)));
    }
    if let Some(tid) = thread_id.filter(|s| !s.trim().is_empty()) {
        let id = tid.clone();
        let thread = state
            .db
            .call(move |c| threads::get(c, &id))
            .await?
            .ok_or_else(|| AppError::NotFound(crate::tr!("chat {tid}", "chat {tid}")))?;
        if let Some(cwd) = thread.cwd.filter(|s| !s.trim().is_empty()) {
            return Ok(Some(PathBuf::from(cwd)));
        }
        if let Some(pid) = thread.project_id {
            let proj = state.db.call(move |c| projects::get(c, &pid)).await?;
            if let Some(p) = proj {
                return Ok(Some(PathBuf::from(p.path)));
            }
        }
    }
    Ok(None)
}

async fn known_project_cwds(
    state: &AppState,
    project_id: Option<String>,
    thread_id: Option<String>,
) -> AppResult<Vec<PathBuf>> {
    let mut cwds = Vec::new();
    if let Some(dir) = resolve_cwd(state, project_id, thread_id).await? {
        cwds.push(dir);
    }
    let projs = state.db.call(|c| projects::list(c)).await?;
    for p in projs {
        let pb = PathBuf::from(p.path);
        if !cwds.contains(&pb) {
            cwds.push(pb);
        }
    }
    Ok(cwds)
}

pub(crate) async fn list_agent_extensions_inner(
    state: &AppState,
    project_id: Option<String>,
    thread_id: Option<String>,
    agent: Option<AgentKind>,
) -> AppResult<AgentExtensionsSnapshot> {
    let cwd = resolve_cwd(state, project_id, thread_id).await?;
    let neuron_mcp_enabled = crate::util::neuron_exe().is_ok();
    Ok(extensions::snapshot(cwd, agent, neuron_mcp_enabled).await)
}

/// Inspect configured MCP servers, skills, and config locations (global, per-project, or per-thread).
#[tauri::command]
pub async fn list_agent_extensions(
    state: State<'_, Shared>,
    project_id: Option<String>,
    thread_id: Option<String>,
    agent: Option<AgentKind>,
) -> AppResult<AgentExtensionsSnapshot> {
    list_agent_extensions_inner(&state, project_id, thread_id, agent).await
}

pub(crate) async fn read_skill_file_inner(
    state: &AppState,
    path: String,
    project_id: Option<String>,
    thread_id: Option<String>,
) -> AppResult<SkillDocument> {
    let Some(home) = extensions::home_dir() else {
        return Err(AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")));
    };
    let cwds = known_project_cwds(state, project_id, thread_id).await?;
    let target = PathBuf::from(path);
    tokio::task::spawn_blocking(move || extensions::read_skill_document(&target, &home, &cwds)).await?
}

/// Read a `SKILL.md` (or Claude command `.md`) file for in-app preview (path restricted to allowed skill roots).
#[tauri::command]
pub async fn read_skill_file(
    state: State<'_, Shared>,
    path: String,
    project_id: Option<String>,
    thread_id: Option<String>,
) -> AppResult<SkillDocument> {
    read_skill_file_inner(&state, path, project_id, thread_id).await
}

/// Open an extension config file or skill file/folder locally with the OS default handler.
/// Local-only: never exposed to paired remote devices.
#[tauri::command]
pub async fn open_extension_path(
    state: State<'_, Shared>,
    path: String,
    project_id: Option<String>,
    thread_id: Option<String>,
) -> AppResult<()> {
    let Some(home) = extensions::home_dir() else {
        return Err(AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")));
    };
    let cwds = known_project_cwds(&state, project_id, thread_id).await?;
    let target = PathBuf::from(path);
    tokio::task::spawn_blocking(move || {
        if !target.exists() {
            return Err(AppError::NotFound(crate::tr!("fichier ou dossier introuvable", "file or folder not found")));
        }
        if !extensions::is_allowed_open_path(&target, &home, &cwds) {
            return Err(AppError::Invalid(crate::tr!(
                "chemin hors des emplacements MCP et skills autorisés",
                "path is outside allowed MCP and skill locations"
            )));
        }
        crate::util::open_with_system(&target)?;
        Ok(())
    })
    .await?
}

/// Add an MCP server via the target CLI's official `mcp add` command (local only).
#[tauri::command]
pub async fn add_mcp_server(state: State<'_, Shared>, input: AddMcpServerInput) -> AppResult<()> {
    let agent = input.agent;
    let cwd = resolve_cwd(&state, input.project_id.clone(), None).await?;
    manage::add_mcp_server(input, cwd.as_deref()).await?;
    crate::agents::slash::invalidate(Some(agent), None);
    Ok(())
}

/// Remove an MCP server via the target CLI's official `mcp remove` command (local only).
#[tauri::command]
pub async fn remove_mcp_server(
    state: State<'_, Shared>,
    agent: AgentKind,
    name: String,
    scope: ExtensionScope,
    project_id: Option<String>,
) -> AppResult<()> {
    let cwd = resolve_cwd(&state, project_id, None).await?;
    manage::remove_mcp_server(agent, name, scope, cwd.as_deref()).await?;
    crate::agents::slash::invalidate(Some(agent), None);
    Ok(())
}

/// Enable or disable an MCP server (Antigravity global via CLI, or Claude Code per project). Local only.
#[tauri::command]
pub async fn set_mcp_enabled(
    state: State<'_, Shared>,
    agent: AgentKind,
    name: String,
    scope: ExtensionScope,
    enabled: bool,
    project_id: Option<String>,
) -> AppResult<()> {
    let Some(home) = extensions::home_dir() else {
        return Err(AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")));
    };
    let cwd = resolve_cwd(&state, project_id, None).await?;
    manage::set_mcp_enabled(agent, name, scope, enabled, cwd.as_deref(), &home).await?;
    crate::agents::slash::invalidate(Some(agent), None);
    Ok(())
}

/// Opt-in health check for a single MCP server (local only).
#[tauri::command]
pub async fn check_mcp_health(
    state: State<'_, Shared>,
    agent: AgentKind,
    name: String,
    project_id: Option<String>,
) -> AppResult<McpHealthResult> {
    let Some(home) = extensions::home_dir() else {
        return Err(AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")));
    };
    let cwd = resolve_cwd(&state, project_id, None).await?;
    manage::check_mcp_health(agent, name, cwd.as_deref(), &home).await
}

/// Create a new `<root>/<name>/SKILL.md` file (local only). Returns the created file path.
#[tauri::command]
pub async fn create_skill(state: State<'_, Shared>, input: CreateSkillInput) -> AppResult<String> {
    let Some(home) = extensions::home_dir() else {
        return Err(AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")));
    };
    let cwd = resolve_cwd(&state, input.project_id.clone(), None).await?;
    let path = tokio::task::spawn_blocking(move || manage::create_skill(&input, &home, cwd.as_deref())).await??;
    crate::agents::slash::invalidate(None, None);
    Ok(path)
}

/// Delete a user/project skill folder (or unlink a symlink/junction without deleting its external target). Local only.
#[tauri::command]
pub async fn delete_skill(state: State<'_, Shared>, file_path: String, project_id: Option<String>) -> AppResult<()> {
    let Some(home) = extensions::home_dir() else {
        return Err(AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")));
    };
    let cwds = known_project_cwds(&state, project_id, None).await?;
    let target = PathBuf::from(file_path);
    tokio::task::spawn_blocking(move || manage::delete_skill(&target, &home, &cwds)).await??;
    crate::agents::slash::invalidate(None, None);
    Ok(())
}

/// Enable or disable an installed plugin through its CLI (`claude plugin enable|disable`, `agy plugin …`). Local only.
#[tauri::command]
pub async fn set_plugin_enabled(
    state: State<'_, Shared>,
    agent: AgentKind,
    id: String,
    scope: ExtensionScope,
    enabled: bool,
    project_id: Option<String>,
) -> AppResult<()> {
    let cwd = resolve_cwd(&state, project_id, None).await?;
    plugins::set_enabled(agent, &id, scope, enabled, cwd.as_deref()).await
}

/// Uninstall a plugin through its CLI (`claude plugin uninstall`, `codex plugin remove`, `agy plugin uninstall`).
/// Local only.
#[tauri::command]
pub async fn uninstall_plugin(
    state: State<'_, Shared>,
    agent: AgentKind,
    id: String,
    scope: ExtensionScope,
    project_id: Option<String>,
) -> AppResult<()> {
    let cwd = resolve_cwd(&state, project_id, None).await?;
    plugins::uninstall(agent, &id, scope, cwd.as_deref()).await
}

fn home() -> AppResult<PathBuf> {
    extensions::home_dir()
        .ok_or_else(|| AppError::Other(crate::tr!("dossier personnel introuvable", "home directory not found")))
}

/// One page of the plugin store (catalogs of the CLIs' marketplaces, filtered and sorted in Rust). Local only.
#[tauri::command]
pub async fn search_plugin_catalog(state: State<'_, Shared>, query: CatalogQuery) -> AppResult<CatalogPage> {
    Ok(catalog::search(query, &home()?, &state.paths.data_dir).await)
}

/// Component inventory and projected token cost of a Claude plugin (`claude plugin details`). Local only.
#[tauri::command]
pub async fn plugin_details(agent: AgentKind, id: String) -> AppResult<String> {
    catalog::details(agent, &id).await
}

/// Install a plugin through its CLI (`claude plugin install`, `codex plugin add`, `agy plugin install`). Local only.
#[tauri::command]
pub async fn install_plugin(state: State<'_, Shared>, input: InstallPluginInput) -> AppResult<()> {
    let cwd = resolve_cwd(&state, input.project_id.clone(), None).await?;
    catalog::install(&input, cwd.as_deref()).await
}

/// Update a Claude plugin to its latest version. Local only.
#[tauri::command]
pub async fn update_plugin(
    state: State<'_, Shared>,
    agent: AgentKind,
    id: String,
    project_id: Option<String>,
) -> AppResult<()> {
    let cwd = resolve_cwd(&state, project_id, None).await?;
    catalog::update(agent, &id, cwd.as_deref()).await
}

#[derive(serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MarketplaceList {
    pub marketplaces: Vec<MarketplaceEntry>,
    pub warnings: Vec<String>,
}

/// Marketplaces configured in Claude Code, Antigravity and Codex. Local only.
#[tauri::command]
pub async fn list_plugin_marketplaces() -> AppResult<MarketplaceList> {
    let (marketplaces, warnings) = catalog::list_marketplaces(&home()?).await;
    Ok(MarketplaceList { marketplaces, warnings })
}

/// Add a marketplace (`owner/repo`, git URL or path) to a CLI. Local only.
#[tauri::command]
pub async fn add_plugin_marketplace(agent: AgentKind, source: String) -> AppResult<()> {
    catalog::add_marketplace(agent, &source).await
}

/// Remove a marketplace from a CLI. Local only.
#[tauri::command]
pub async fn remove_plugin_marketplace(agent: AgentKind, name: String) -> AppResult<()> {
    catalog::remove_marketplace(agent, &name).await
}

/// Refresh a CLI's marketplace snapshots (new plugins, versions). Local only.
#[tauri::command]
pub async fn update_plugin_marketplaces(agent: AgentKind) -> AppResult<()> {
    catalog::update_marketplaces(agent).await
}

/// Antigravity: import the plugins installed in Claude Code (`agy plugin import claude`). Local only.
#[tauri::command]
pub async fn import_claude_plugins_into_antigravity() -> AppResult<String> {
    catalog::import_into_antigravity().await
}
