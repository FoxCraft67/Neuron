//! Group chats: participants, shared task board and the state shown by the UI (see `crate::group`).

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

use crate::agents::events::{AgentKind, ThreadStatus};
use crate::db::chat::{self, ChatItem};
use crate::db::threads::ThreadSummary;
use crate::error::{AppError, AppResult};

macro_rules! text_enum {
    ($ty:ident { $($variant:ident = $text:literal),+ $(,)? } default $default:ident) => {
        impl $ty {
            pub fn as_str(self) -> &'static str {
                match self { $($ty::$variant => $text),+ }
            }
            pub fn parse(value: &str) -> Self {
                match value { $($text => $ty::$variant,)+ _ => $ty::$default }
            }
        }
    };
}

/// Where a group is in its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GroupPhase {
    Idle,
    Running,
    /// Turn limit reached, or Neuron closed while the agents worked: the user can resume.
    Paused,
    Done,
    Stopped,
}
text_enum!(GroupPhase { Idle = "idle", Running = "running", Paused = "paused", Done = "done", Stopped = "stopped" } default Idle);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GroupTaskStatus {
    Open,
    Doing,
    Done,
}
text_enum!(GroupTaskStatus { Open = "open", Doing = "doing", Done = "done" } default Open);

/// Who wrote a message of the group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupAuthor {
    /// The participant's own (hidden) chat.
    pub thread_id: String,
    pub handle: String,
    pub agent: AgentKind,
}

/// What a participant did to write a message: read on demand with `get_group_work`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupWork {
    /// Range of the participant's own timeline (inclusive).
    #[ts(type = "number")]
    pub from_seq: i64,
    #[ts(type = "number")]
    pub to_seq: i64,
    pub tools: u32,
    pub files: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GroupNoticeLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupMember {
    pub thread_id: String,
    pub handle: String,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub status: ThreadStatus,
    /// Turns taken since the user's last message.
    pub turns: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupTask {
    pub n: u32,
    pub title: String,
    /// Handle of the participant in charge.
    pub owner: Option<String>,
    /// Its chat id.
    pub owner_id: Option<String>,
    pub status: GroupTaskStatus,
    /// Files or folders reserved by the owner while the task is in progress.
    pub files: Vec<String>,
    /// The owner was already reminded of it since its last progress.
    #[serde(skip)]
    #[ts(skip)]
    pub nudged: bool,
    /// Chat id of the participant that wrote it.
    #[serde(skip)]
    #[ts(skip)]
    pub given_by: Option<String>,
}

/// A group as shown by the UI.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupState {
    pub phase: GroupPhase,
    pub max_turns: u32,
    /// In order; the first one coordinates.
    pub members: Vec<GroupMember>,
    pub tasks: Vec<GroupTask>,
}

/// Scheduling fields of a participant.
#[derive(Debug, Clone)]
pub struct MemberRow {
    pub thread_id: String,
    pub handle: String,
    pub agent: AgentKind,
    pub seen_seq: i64,
    pub turns: u32,
    pub wake: u8,
    /// Last group message not written by this participant.
    pub last_other: i64,
}

pub fn create(conn: &Connection, group_id: &str, max_turns: u32) -> AppResult<()> {
    conn.execute("INSERT INTO group_chats (thread_id, max_turns) VALUES (?1, ?2)", params![group_id, max_turns])?;
    Ok(())
}

pub fn add_member(conn: &Connection, group_id: &str, thread_id: &str, position: usize, handle: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO group_members (thread_id, group_id, position, handle) VALUES (?1, ?2, ?3, ?4)",
        params![thread_id, group_id, position as i64, handle],
    )?;
    Ok(())
}

pub fn set_handle(conn: &Connection, thread_id: &str, handle: &str) -> AppResult<()> {
    conn.execute("UPDATE group_members SET handle = ?2 WHERE thread_id = ?1", params![thread_id, handle])?;
    Ok(())
}

pub fn is_group(conn: &Connection, thread_id: &str) -> AppResult<bool> {
    Ok(conn.query_row("SELECT 1 FROM group_chats WHERE thread_id = ?1", [thread_id], |_| Ok(())).optional()?.is_some())
}

/// Group a hidden participant belongs to.
pub fn group_of(conn: &Connection, thread_id: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row("SELECT group_id FROM threads WHERE id = ?1 AND deleted_at IS NULL", [thread_id], |r| r.get(0))
        .optional()?
        .flatten())
}

/// Participants' chat ids, in order (empty when `group_id` is not a group).
pub fn member_ids(conn: &Connection, group_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare_cached("SELECT thread_id FROM group_members WHERE group_id = ?1 ORDER BY position")?;
    let rows = stmt.query_map([group_id], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn author(conn: &Connection, member_id: &str) -> AppResult<GroupAuthor> {
    conn.query_row(
        "SELECT m.handle, t.agent FROM group_members m JOIN threads t ON t.id = m.thread_id WHERE m.thread_id = ?1",
        [member_id],
        |r| Ok(GroupAuthor { thread_id: member_id.to_string(), handle: r.get(0)?, agent: r.get(1)? }),
    )
    .optional()?
    .ok_or_else(|| AppError::NotFound(crate::tr!("participant introuvable", "participant not found")))
}

pub fn tasks(conn: &Connection, group_id: &str) -> AppResult<Vec<GroupTask>> {
    let mut stmt = conn.prepare_cached(
        "SELECT k.n, k.title, m.handle, k.owner, k.status, k.files_json, k.nudged, k.given_by
         FROM group_tasks k LEFT JOIN group_members m ON m.thread_id = k.owner
         WHERE k.group_id = ?1 ORDER BY k.n",
    )?;
    let rows = stmt.query_map([group_id], |r| {
        Ok(GroupTask {
            n: r.get(0)?,
            title: r.get(1)?,
            owner: r.get(2)?,
            owner_id: r.get(3)?,
            status: GroupTaskStatus::parse(&r.get::<_, String>(4)?),
            files: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
            nudged: r.get(6)?,
            given_by: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn state(conn: &Connection, group_id: &str) -> AppResult<Option<GroupState>> {
    let head: Option<(String, u32)> = conn
        .query_row("SELECT phase, max_turns FROM group_chats WHERE thread_id = ?1", [group_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((phase, max_turns)) = head else { return Ok(None) };
    let mut stmt = conn.prepare_cached(
        "SELECT m.thread_id, m.handle, t.agent, t.model, t.effort, t.status, m.turns
         FROM group_members m JOIN threads t ON t.id = m.thread_id
         WHERE m.group_id = ?1 ORDER BY m.position",
    )?;
    let members = stmt
        .query_map([group_id], |r| {
            Ok(GroupMember {
                thread_id: r.get(0)?,
                handle: r.get(1)?,
                agent: r.get(2)?,
                model: r.get(3)?,
                effort: r.get(4)?,
                status: r.get(5)?,
                turns: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(Some(GroupState { phase: GroupPhase::parse(&phase), max_turns, members, tasks: tasks(conn, group_id)? }))
}

/// Fills `group` on the group chats of a list; their tokens and cost are their participants'.
pub fn attach(conn: &Connection, list: &mut [ThreadSummary]) -> AppResult<()> {
    let groups: std::collections::HashSet<String> = conn
        .prepare_cached("SELECT thread_id FROM group_chats")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if groups.is_empty() {
        return Ok(());
    }
    for t in list.iter_mut().filter(|t| groups.contains(&t.id)) {
        t.group = state(conn, &t.id)?;
        (t.tokens, t.cost_usd) = conn.query_row(
            "SELECT COALESCE(SUM(input_tokens + output_tokens), 0), COALESCE(SUM(cost_usd), 0.0) FROM token_usage
             WHERE thread_id IN (SELECT thread_id FROM group_members WHERE group_id = ?1)",
            [&t.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    }
    Ok(())
}

pub fn member_rows(conn: &Connection, group_id: &str) -> AppResult<Vec<MemberRow>> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.thread_id, m.handle, t.agent, m.seen_seq, m.turns, m.wake,
                COALESCE((SELECT MAX(seq) FROM messages g WHERE g.thread_id = m.group_id
                          AND COALESCE(json_extract(g.meta_json, '$.group.author.threadId'), '') != m.thread_id), 0)
         FROM group_members m JOIN threads t ON t.id = m.thread_id WHERE m.group_id = ?1 ORDER BY m.position",
    )?;
    let rows = stmt.query_map([group_id], |r| {
        Ok(MemberRow {
            thread_id: r.get(0)?,
            handle: r.get(1)?,
            agent: r.get(2)?,
            seen_seq: r.get(3)?,
            turns: r.get(4)?,
            wake: r.get(5)?,
            last_other: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// `(phase, max_turns, round_seq)`.
pub fn head(conn: &Connection, group_id: &str) -> AppResult<Option<(GroupPhase, u32, i64)>> {
    Ok(conn
        .query_row("SELECT phase, max_turns, round_seq FROM group_chats WHERE thread_id = ?1", [group_id], |r| {
            Ok((GroupPhase::parse(&r.get::<_, String>(0)?), r.get(1)?, r.get(2)?))
        })
        .optional()?)
}

pub fn save_member(conn: &Connection, thread_id: &str, seen_seq: i64, turns: u32, wake: u8) -> AppResult<()> {
    conn.execute(
        "UPDATE group_members SET seen_seq = ?2, turns = ?3, wake = ?4 WHERE thread_id = ?1",
        params![thread_id, seen_seq, turns, wake],
    )?;
    Ok(())
}

/// Not while the group is deleted: agents being stopped would undo [`pause`].
pub fn save_head(conn: &Connection, group_id: &str, phase: GroupPhase, round_seq: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE group_chats SET phase = ?2, round_seq = ?3
         WHERE thread_id = ?1 AND EXISTS (SELECT 1 FROM threads WHERE id = ?1 AND deleted_at IS NULL)",
        params![group_id, phase.as_str(), round_seq],
    )?;
    Ok(())
}

pub fn set_max_turns(conn: &Connection, group_id: &str, max_turns: u32) -> AppResult<()> {
    conn.execute("UPDATE group_chats SET max_turns = ?2 WHERE thread_id = ?1", params![group_id, max_turns])?;
    Ok(())
}

/// At startup no agent runs: groups that were working wait for the user to resume them.
pub fn pause_interrupted(conn: &Connection) -> AppResult<usize> {
    Ok(conn.execute("UPDATE group_chats SET phase = 'paused' WHERE phase = 'running'", [])?)
}

/// A deleted group no longer works; restored, it can be resumed.
pub fn pause(conn: &Connection, group_id: &str) -> AppResult<()> {
    conn.execute("UPDATE group_chats SET phase = 'paused' WHERE thread_id = ?1 AND phase = 'running'", [group_id])?;
    Ok(())
}

// ---- messages ---------------------------------------------------------------------------------

/// A message of the group as handed to a participant.
#[derive(Debug, Clone)]
pub struct GroupMessage {
    pub seq: i64,
    /// `None`: the user, or Neuron itself (`notice`).
    pub author: Option<GroupAuthor>,
    pub notice: bool,
    pub text: String,
    pub attachments: Vec<crate::attachments::Attachment>,
    /// Inter-chat delegation depth of a message sent by another chat.
    pub depth: u32,
}

/// Messages after `after` (exclusive), oldest first, without those of `except`; the last `limit` ones.
pub fn messages_since(
    conn: &Connection,
    group_id: &str,
    after: i64,
    except: Option<&str>,
    limit: u32,
) -> AppResult<Vec<GroupMessage>> {
    let mut stmt = conn.prepare_cached(
        "SELECT seq, role, content, meta_json FROM messages
         WHERE thread_id = ?1 AND seq > ?2 AND role IN ('user', 'assistant', 'group_notice')
           AND COALESCE(json_extract(meta_json, '$.group.author.threadId'), '') != ?3
         ORDER BY seq DESC LIMIT ?4",
    )?;
    let mut list: Vec<GroupMessage> = stmt
        .query_map(params![group_id, after, except.unwrap_or("-"), limit], |r| {
            let meta: Value =
                r.get::<_, Option<String>>(3)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
            let notice = r.get::<_, String>(1)? == "group_notice";
            Ok(GroupMessage {
                seq: r.get(0)?,
                author: meta
                    .pointer("/group/author")
                    .filter(|_| !notice)
                    .and_then(|a| serde_json::from_value(a.clone()).ok()),
                notice,
                text: r.get(2)?,
                attachments: meta
                    .get("attachments")
                    .and_then(|a| serde_json::from_value(a.clone()).ok())
                    .unwrap_or_default(),
                depth: meta.pointer("/interChat/depth").and_then(Value::as_u64).unwrap_or(0) as u32,
            })
        })?
        .collect::<Result<_, _>>()?;
    list.reverse();
    Ok(list)
}

/// Adds a participant's message to the group. Returns the timeline item and its position.
pub fn insert_post(
    conn: &Connection,
    group_id: &str,
    author: &GroupAuthor,
    text: &str,
    work: Option<&GroupWork>,
    now: i64,
) -> AppResult<(ChatItem, i64)> {
    let id = uuid::Uuid::new_v4().to_string();
    let seq = chat::next_seq(conn, group_id)?;
    let meta = json!({ "group": { "author": author, "work": work } });
    chat::insert_message(conn, &id, group_id, "assistant", text, Some(&meta), now)?;
    let item = ChatItem::GroupPost { id, author: author.clone(), text: text.to_string(), work: work.cloned(), ts: now };
    Ok((item, seq))
}

pub fn insert_notice(
    conn: &Connection,
    group_id: &str,
    level: GroupNoticeLevel,
    author: Option<&GroupAuthor>,
    text: &str,
    now: i64,
) -> AppResult<(ChatItem, i64)> {
    let id = uuid::Uuid::new_v4().to_string();
    let seq = chat::next_seq(conn, group_id)?;
    let meta = json!({ "notice": { "level": level, "author": author } });
    chat::insert_message(conn, &id, group_id, "group_notice", text, Some(&meta), now)?;
    let item = ChatItem::GroupNotice { id, level, author: author.cloned(), text: text.to_string(), ts: now };
    Ok((item, seq))
}

/// What a participant produced since its last published message.
#[derive(Debug, Default)]
pub struct TurnOutput {
    pub text: String,
    pub error: Option<String>,
    pub work: Option<GroupWork>,
}

/// Reads (and marks as published) what `member_id` produced since the last call.
pub fn take_output(conn: &Connection, member_id: &str) -> AppResult<TurnOutput> {
    let from: i64 =
        conn.query_row("SELECT published_seq FROM group_members WHERE thread_id = ?1", [member_id], |r| r.get(0))?;
    let to = chat::next_seq(conn, member_id)? - 1;
    if to <= from {
        return Ok(TurnOutput::default());
    }
    let last = |role: &str| -> AppResult<Option<String>> {
        Ok(conn
            .query_row(
                "SELECT content FROM messages WHERE thread_id = ?1 AND role = ?2 AND seq > ?3 AND TRIM(content) != ''
                 ORDER BY seq DESC LIMIT 1",
                params![member_id, role, from],
                |r| r.get(0),
            )
            .optional()?)
    };
    let text = last("assistant")?.unwrap_or_default();
    let error = last("error")?;
    let mut tools = 0u32;
    let mut files = std::collections::HashSet::new();
    {
        let mut stmt =
            conn.prepare_cached("SELECT changes_json FROM tool_calls WHERE thread_id = ?1 AND seq > ?2 AND seq <= ?3")?;
        let rows = stmt.query_map(params![member_id, from, to], |r| r.get::<_, Option<String>>(0))?;
        for row in rows {
            tools += 1;
            let changes: Vec<Value> = row?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            files.extend(changes.iter().filter_map(|c| c.get("path").and_then(Value::as_str)).map(str::to_string));
        }
    }
    conn.execute("UPDATE group_members SET published_seq = ?2 WHERE thread_id = ?1", params![member_id, to])?;
    let work = GroupWork { from_seq: from + 1, to_seq: to, tools, files: files.len() as u32 };
    Ok(TurnOutput { text, error, work: Some(work) })
}

/// The steps behind a message of the group: tools, thinking and intermediate texts, without the message itself.
pub fn work_items(conn: &Connection, member_id: &str, from_seq: i64, to_seq: i64) -> AppResult<Vec<ChatItem>> {
    let mut items = chat::history_range(conn, member_id, from_seq, to_seq)?;
    if let Some(last) = items.iter().rposition(|i| matches!(i, ChatItem::Text { text, .. } if !text.trim().is_empty()))
    {
        items.remove(last);
    }
    items.retain(|i| !matches!(i, ChatItem::User { .. } | ChatItem::Turn { .. }));
    Ok(items)
}

// ---- shared tasks -----------------------------------------------------------------------------

/// `./src\ui/**` → `src/ui` (a file, or a folder and everything in it). Absolute paths are made relative to `cwd`.
pub fn normalize_path(raw: &str, cwd: Option<&str>) -> String {
    let slashed = |s: &str| s.trim().replace('\\', "/");
    let mut path = slashed(raw);
    if let Some(root) = cwd.map(slashed) {
        let root = root.trim_end_matches('/');
        if let (Some(head), Some(rest)) = (path.get(..root.len()), path.get(root.len()..))
            && !root.is_empty()
            && head.eq_ignore_ascii_case(root)
            && rest.starts_with('/')
        {
            path = rest[1..].to_string();
        }
    }
    let path = path.trim_start_matches("./").trim_end_matches("/**").trim_end_matches("/*").trim_end_matches('/');
    if cfg!(windows) { path.to_lowercase() } else { path.to_string() }
}

/// Whether two normalized reservations share a file.
pub fn overlaps(a: &str, b: &str) -> bool {
    let inside = |file: &str, dir: &str| file.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'));
    !a.is_empty() && !b.is_empty() && (a == b || inside(a, b) || inside(b, a))
}

fn normalize_files(files: &[String], cwd: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = files.iter().map(|f| normalize_path(f, cwd)).filter(|f| !f.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}

pub fn add_task(
    conn: &Connection,
    group_id: &str,
    title: &str,
    owner: Option<&str>,
    files: &[String],
    cwd: Option<&str>,
    now: i64,
) -> AppResult<u32> {
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::Invalid(crate::tr!("title manquant", "missing title")));
    }
    let n: u32 =
        conn.query_row("SELECT COALESCE(MAX(n), 0) + 1 FROM group_tasks WHERE group_id = ?1", [group_id], |r| {
            r.get(0)
        })?;
    conn.execute(
        "INSERT INTO group_tasks (group_id, n, title, owner, files_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![group_id, n, title, owner, serde_json::to_string(&normalize_files(files, cwd))?, now],
    )?;
    Ok(n)
}

pub fn set_given_by(conn: &Connection, group_id: &str, n: u32, member: &str) -> AppResult<()> {
    conn.execute("UPDATE group_tasks SET given_by = ?3 WHERE group_id = ?1 AND n = ?2", params![group_id, n, member])?;
    Ok(())
}

/// `worker` finished task `n`: who gets its report, once everything that participant handed out is done.
pub fn reports_to(conn: &Connection, group_id: &str, n: u32, worker: &str) -> AppResult<Option<String>> {
    let tasks = tasks(conn, group_id)?;
    let boss = tasks.iter().find(|t| t.n == n).and_then(|t| t.given_by.clone()).filter(|b| b != worker);
    let left = |b: &str| {
        tasks.iter().any(|t| {
            t.given_by.as_deref() == Some(b) && t.owner_id.as_deref() != Some(b) && t.status != GroupTaskStatus::Done
        })
    };
    Ok(boss.filter(|b| !left(b)))
}

fn task(conn: &Connection, group_id: &str, n: u32) -> AppResult<GroupTask> {
    tasks(conn, group_id)?
        .into_iter()
        .find(|t| t.n == n)
        .ok_or_else(|| AppError::NotFound(crate::tr!("aucune tâche #{n}", "no task #{n}")))
}

/// Someone else's work in progress on one of `files`.
pub fn reserved_by_other(
    conn: &Connection,
    group_id: &str,
    member_id: &str,
    files: &[String],
) -> AppResult<Option<(GroupTask, String)>> {
    for t in tasks(conn, group_id)? {
        if t.status != GroupTaskStatus::Doing || t.owner_id.as_deref() == Some(member_id) {
            continue;
        }
        if let Some(file) = files.iter().find(|f| t.files.iter().any(|r| overlaps(r, f))) {
            let file = file.clone();
            return Ok(Some((t, file)));
        }
    }
    Ok(None)
}

/// Takes a task and reserves its files (in one step: the whole call holds the database).
pub fn claim_task(
    conn: &Connection,
    group_id: &str,
    member_id: &str,
    n: u32,
    files: &[String],
    cwd: Option<&str>,
    now: i64,
) -> AppResult<GroupTask> {
    let current = task(conn, group_id, n)?;
    if current.status == GroupTaskStatus::Done {
        return Err(AppError::Invalid(crate::tr!("la tâche #{n} est déjà terminée", "task #{n} is already done")));
    }
    if let Some(owner) = current.owner.as_deref().filter(|_| current.owner_id.as_deref() != Some(member_id)) {
        return Err(AppError::Invalid(crate::tr!(
            "la tâche #{n} est déjà prise par {owner}",
            "task #{n} is already taken by {owner}"
        )));
    }
    let files = if files.is_empty() { current.files } else { normalize_files(files, cwd) };
    if let Some((other, file)) = reserved_by_other(conn, group_id, member_id, &files)? {
        let owner = other.owner.unwrap_or_default();
        return Err(AppError::Invalid(crate::tr!(
            "« {file} » est réservé par {owner} (tâche #{}) : vois avec {owner} ou choisis d'autres fichiers",
            "“{file}” is reserved by {owner} (task #{}): agree with {owner} or pick other files",
            other.n
        )));
    }
    conn.execute(
        "UPDATE group_tasks SET owner = ?3, status = 'doing', files_json = ?4, nudged = 0, updated_at = ?5
         WHERE group_id = ?1 AND n = ?2",
        params![group_id, n, member_id, serde_json::to_string(&files)?, now],
    )?;
    task(conn, group_id, n)
}

/// Ends (`done`) or gives back a task; only its owner can, or anyone when it has none.
pub fn close_task(
    conn: &Connection,
    group_id: &str,
    member_id: &str,
    n: u32,
    done: bool,
    now: i64,
) -> AppResult<GroupTask> {
    let current = task(conn, group_id, n)?;
    if let Some(owner) = current.owner.as_deref().filter(|_| current.owner_id.as_deref() != Some(member_id)) {
        return Err(AppError::Invalid(crate::tr!(
            "la tâche #{n} appartient à {owner}",
            "task #{n} belongs to {owner}"
        )));
    }
    if done {
        conn.execute(
            "UPDATE group_tasks SET status = 'done', owner = ?3, nudged = 0, updated_at = ?4
             WHERE group_id = ?1 AND n = ?2",
            params![group_id, n, member_id, now],
        )?;
    } else {
        conn.execute(
            "UPDATE group_tasks SET status = 'open', owner = NULL, nudged = 0, updated_at = ?3
             WHERE group_id = ?1 AND n = ?2",
            params![group_id, n, now],
        )?;
    }
    task(conn, group_id, n)
}

pub fn mark_nudged(conn: &Connection, group_id: &str, member_id: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE group_tasks SET nudged = 1 WHERE group_id = ?1 AND owner = ?2 AND status != 'done'",
        params![group_id, member_id],
    )?;
    Ok(())
}
