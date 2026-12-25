//! `neuron_group`: the MCP tool of a group's participants (conversation and shared tasks). Runs in the app, through the
//! control channel; the caller is the chat its session token was issued for, never an argument.

use serde::Deserialize;

use crate::db::groups;
use crate::db::threads;
use crate::error::{AppError, AppResult};
use crate::group::names::{Named, mentions};
use crate::state::Shared;
use crate::util::now_ms;

const READ_DEFAULT: u32 = 20;
const READ_MAX: u32 = 60;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GroupToolInput {
    pub action: String,
    pub text: Option<String>,
    pub title: Option<String>,
    /// Handle of a participant.
    pub assignee: Option<String>,
    pub id: Option<u32>,
    pub files: Vec<String>,
    pub limit: Option<u32>,
}

fn board(tasks: &[groups::GroupTask]) -> String {
    if tasks.is_empty() {
        return crate::tr!("Aucune tâche.", "No tasks.");
    }
    tasks.iter().map(super::task_line).collect::<Vec<_>>().join("\n")
}

/// Runs one action of the participant `caller` and returns the text for its agent.
pub async fn run(state: &Shared, caller: &str, input: GroupToolInput) -> AppResult<String> {
    let me = caller.to_string();
    let (group, cwd) = state
        .db
        .call(move |c| {
            let group = groups::group_of(c, &me)?.ok_or_else(super::not_a_member)?;
            Ok((group, threads::runtime(c, &me)?.and_then(|r| r.cwd)))
        })
        .await?;
    let (me, gid) = (caller.to_string(), group.clone());
    let action = input.action.trim().to_string();
    match action.as_str() {
        "post" => {
            state.groups.post(caller, input.text.as_deref().unwrap_or_default()).await?;
            Ok(crate::tr!("Message publié dans le chat de groupe.", "Message posted in the group chat."))
        }
        "read" => {
            let limit = input.limit.unwrap_or(READ_DEFAULT).clamp(1, READ_MAX);
            let messages = state.db.call(move |c| groups::messages_since(c, &gid, 0, None, limit)).await?;
            let lines: Vec<String> = messages
                .iter()
                .map(|m| {
                    let from = match (&m.author, m.notice) {
                        (_, true) => "Neuron",
                        (Some(a), _) => a.handle.as_str(),
                        (None, false) => crate::i18n::pick("Utilisateur", "User"),
                    };
                    format!("<message de=\"{from}\">\n{}\n</message>", m.text.replace("message de=", "message_de="))
                })
                .collect();
            Ok(lines.join("\n\n"))
        }
        "tasks" => Ok(board(&state.db.call(move |c| groups::tasks(c, &gid)).await?)),
        "add_task" | "claim" | "complete" | "release" => {
            let act = action.clone();
            let (text, assigned, boss) = state
                .db
                .call(move |c| {
                    let now = now_ms();
                    let need_id = || input.id.ok_or_else(|| AppError::Invalid(crate::tr!("id manquant", "missing id")));
                    let title = input.title.as_deref().unwrap_or_default();
                    let (mut assigned, mut boss) = (None, None);
                    let done = match act.as_str() {
                        "add_task" => {
                            let owner = match input.assignee.as_deref().map(|a| a.trim().trim_start_matches('@')) {
                                Some(name) if !name.is_empty() => {
                                    let members: Vec<Named> = groups::member_rows(c, &gid)?
                                        .into_iter()
                                        .map(|m| Named { id: m.thread_id, handle: m.handle, agent: m.agent })
                                        .collect();
                                    let found = mentions(&format!("@{name}"), &members);
                                    match found.as_slice() {
                                        [one] => Some(one.clone()),
                                        _ => {
                                            let known: Vec<String> = members.into_iter().map(|m| m.handle).collect();
                                            return Err(AppError::Invalid(crate::tr!(
                                                "participant inconnu : {name} (participants : {})",
                                                "unknown participant: {name} (participants: {})",
                                                known.join(", ")
                                            )));
                                        }
                                    }
                                }
                                _ => None,
                            };
                            let n =
                                groups::add_task(c, &gid, title, owner.as_deref(), &input.files, cwd.as_deref(), now)?;
                            groups::set_given_by(c, &gid, n, &me)?;
                            assigned = owner.filter(|o| *o != me);
                            crate::tr!("Tâche #{n} ajoutée.", "Task #{n} added.")
                        }
                        "claim" => {
                            // With a title: a new task, created and taken at once (or not at all).
                            let tx = c.transaction()?;
                            let n = match input.id {
                                Some(n) => n,
                                None => groups::add_task(&tx, &gid, title, None, &input.files, cwd.as_deref(), now)?,
                            };
                            let t = groups::claim_task(&tx, &gid, &me, n, &input.files, cwd.as_deref(), now)?;
                            tx.commit()?;
                            crate::tr!("Tâche prise : {}", "Task taken: {}", super::task_line(&t))
                        }
                        done_or_release => {
                            let done = done_or_release == "complete";
                            let t = groups::close_task(c, &gid, &me, need_id()?, done, now)?;
                            if done {
                                boss = groups::reports_to(c, &gid, t.n, &me)?;
                            }
                            super::task_line(&t)
                        }
                    };
                    Ok((format!("{done}\n\n{}", board(&groups::tasks(c, &gid)?)), assigned, boss))
                })
                .await?;
            state.groups.tasks_changed(&group, assigned, boss.map(|boss| (caller.to_string(), boss)));
            Ok(text)
        }
        other => Err(AppError::Invalid(crate::tr!("action inconnue : {other}", "unknown action: {other}"))),
    }
}
