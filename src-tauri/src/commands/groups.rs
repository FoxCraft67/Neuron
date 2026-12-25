//! Group chats: creation, resuming, settings and the work behind a message (sending, stopping, deleting… go through
//! the ordinary chat commands).

use serde::Deserialize;
use tauri::State;
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::app_settings::GROUP_TURNS;
use crate::attachments::Attachment;
use crate::commands::threads::{NewThreadInput, insert_thread};
use crate::db::chat::ChatItem;
use crate::db::groups;
use crate::db::threads::{self, ThreadSummary};
use crate::error::{AppError, AppResult};
use crate::group::names;
use crate::state::{AppState, Shared};

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupMemberInput {
    pub agent: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewGroupChatInput {
    /// 2 to 4 agents; the first one coordinates.
    pub members: Vec<GroupMemberInput>,
    pub cwd: Option<String>,
    pub project_id: Option<String>,
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub plan_auto_approve: bool,
    pub prompt: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

pub(crate) async fn create_group_chat_inner(state: &Shared, input: NewGroupChatInput) -> AppResult<ThreadSummary> {
    if !crate::group::MEMBERS.contains(&input.members.len()) {
        return Err(AppError::Invalid(crate::tr!(
            "un chat de groupe réunit 2 à 4 agents",
            "a group chat gathers 2 to 4 agents"
        )));
    }
    if input.members.iter().any(|m| m.agent == AgentKind::Generic) {
        return Err(AppError::Invalid(crate::tr!(
            "les CLI génériques ne peuvent pas rejoindre un chat de groupe",
            "generic CLIs cannot join a group chat"
        )));
    }
    let root = crate::attachments::root(&state.paths.data_dir);
    let attachments = crate::attachments::validate(&root, &input.attachments)?;
    let catalog = crate::agents::catalog::known().await;
    let names: Vec<String> =
        input.members.iter().map(|m| names::model_name(&catalog, m.agent, m.model.as_deref())).collect();
    let thread = |agent, model, effort, title| NewThreadInput {
        agent,
        cwd: input.cwd.clone(),
        model,
        effort,
        permission_mode: input.permission_mode.clone(),
        plan_auto_approve: input.plan_auto_approve,
        title,
        project_id: input.project_id.clone(),
        prompt: None,
        attachments: Vec::new(),
        workspace: None,
    };
    let group = insert_thread(state, thread(input.members[0].agent, None, None, None), None).await?;
    let id = group.id;
    let filled = async {
        let gid = id.clone();
        state
            .db
            .call(move |c| {
                let max_turns = crate::app_settings::load(c)?.group_chat.max_turns;
                groups::create(c, &gid, max_turns)
            })
            .await?;
        for (position, (m, handle)) in input.members.iter().zip(names::unique(&names)).enumerate() {
            let own = thread(m.agent, m.model.clone(), m.effort.clone(), Some(handle.clone()));
            let member = insert_thread(state, own, Some(id.clone())).await?;
            let gid = id.clone();
            state.db.call(move |c| groups::add_member(c, &gid, &member.id, position, &handle)).await?;
        }
        AppResult::Ok(())
    }
    .await;
    if let Err(err) = filled {
        // All or nothing (its participants go with it).
        let gid = id.clone();
        state.db.call(move |c| threads::delete(c, &gid)).await?;
        return Err(err);
    }
    let prompt = input.prompt.unwrap_or_default();
    if !prompt.trim().is_empty() || !attachments.is_empty() {
        state.groups.send_user(&id, &prompt, attachments, None).await?;
    }
    state.db.call(move |c| threads::get(c, &id)?.ok_or_else(|| AppError::NotFound(id.clone()))).await
}

/// Create a chat shared by several agents, and send it its first message.
#[tauri::command]
pub async fn create_group_chat(state: State<'_, Shared>, input: NewGroupChatInput) -> AppResult<ThreadSummary> {
    create_group_chat_inner(&state, input).await
}

pub(crate) async fn continue_group_inner(
    state: &AppState,
    thread_id: String,
    member_id: Option<String>,
) -> AppResult<()> {
    state.groups.resume(&thread_id, member_id).await
}

/// Resume a paused or stopped group, or only one of its participants.
#[tauri::command]
pub async fn continue_group(state: State<'_, Shared>, thread_id: String, member_id: Option<String>) -> AppResult<()> {
    continue_group_inner(&state, thread_id, member_id).await
}

pub(crate) async fn set_group_turns_inner(state: &AppState, thread_id: String, max_turns: u32) -> AppResult<()> {
    let max = max_turns.clamp(*GROUP_TURNS.start(), *GROUP_TURNS.end());
    let id = thread_id.clone();
    state.db.call(move |c| groups::set_max_turns(c, &id, max)).await?;
    state.groups.refresh(&thread_id, Some(max));
    Ok(())
}

/// Turns each participant may take after a message of the user (0: no limit).
#[tauri::command]
pub async fn set_group_turns(state: State<'_, Shared>, thread_id: String, max_turns: u32) -> AppResult<()> {
    set_group_turns_inner(&state, thread_id, max_turns).await
}

pub(crate) async fn get_group_work_inner(
    state: &AppState,
    member_id: String,
    from_seq: i64,
    to_seq: i64,
) -> AppResult<Vec<ChatItem>> {
    state.db.call(move |c| groups::work_items(c, &member_id, from_seq, to_seq)).await
}

/// Tools, thinking and intermediate texts behind a participant's message.
#[tauri::command]
pub async fn get_group_work(
    state: State<'_, Shared>,
    member_id: String,
    from_seq: i64,
    to_seq: i64,
) -> AppResult<Vec<ChatItem>> {
    get_group_work_inner(&state, member_id, from_seq, to_seq).await
}
