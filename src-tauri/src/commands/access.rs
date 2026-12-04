//! Agent CLIs: installed? signed in? updates? — and the « Installer » / « Se connecter » / « Mettre à jour » actions.

use tauri::State;

use crate::agents::access::{self, AgentAccess};
use crate::agents::cli_updates::{self, CliUpdateInfo};
use crate::agents::events::AgentKind;
use crate::error::AppResult;
use crate::state::Shared;

/// State of every managed agent (cached 2 min unless `refresh`).
#[tauri::command]
pub async fn agent_access(refresh: Option<bool>) -> AppResult<Vec<AgentAccess>> {
    Ok(access::list(refresh.unwrap_or(false)).await)
}

/// Fresh state of one agent (polled after an install / sign-in).
#[tauri::command]
pub async fn check_agent_access(agent: AgentKind) -> AppResult<AgentAccess> {
    access::check(agent).await
}

/// Opens a PowerShell window running the agent's official installer.
#[tauri::command]
pub async fn install_agent(agent: AgentKind) -> AppResult<()> {
    access::install(agent)
}

/// Opens a PowerShell window running the agent's sign-in.
#[tauri::command]
pub async fn login_agent(agent: AgentKind) -> AppResult<()> {
    access::login(agent)
}

/// Installed / latest version of each agent CLI (`refresh`: asks the registries now).
#[tauri::command]
pub async fn cli_updates(state: State<'_, Shared>, refresh: Option<bool>) -> AppResult<Vec<CliUpdateInfo>> {
    cli_updates::status(&state, refresh.unwrap_or(false)).await
}

/// Opens a terminal running the CLI's own updater (`claude update`, `codex update`, `agy update`).
#[tauri::command]
pub async fn update_cli(agent: AgentKind) -> AppResult<()> {
    access::update(agent)
}
