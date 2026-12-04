//! Quota / subscription cards and their usage within the configured window.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::error::{AppError, AppResult};
use crate::util::{DAY_MS, HOUR_MS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum WindowKind {
    #[serde(rename = "rolling_5h")]
    Rolling5h,
    #[serde(rename = "weekly")]
    Weekly,
    #[serde(rename = "monthly")]
    Monthly,
    /// Prepaid credits: usage counted since the card was created.
    #[serde(rename = "credits")]
    Credits,
    #[serde(rename = "none")]
    None,
}

impl WindowKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WindowKind::Rolling5h => "rolling_5h",
            WindowKind::Weekly => "weekly",
            WindowKind::Monthly => "monthly",
            WindowKind::Credits => "credits",
            WindowKind::None => "none",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "rolling_5h" => WindowKind::Rolling5h,
            "weekly" => WindowKind::Weekly,
            "monthly" => WindowKind::Monthly,
            "credits" => WindowKind::Credits,
            _ => WindowKind::None,
        }
    }

    /// Length of a rolling window, if any.
    pub fn duration_ms(self) -> Option<i64> {
        match self {
            WindowKind::Rolling5h => Some(5 * HOUR_MS),
            WindowKind::Weekly => Some(7 * DAY_MS),
            WindowKind::Monthly => Some(30 * DAY_MS),
            WindowKind::Credits | WindowKind::None => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum QuotaUnit {
    /// input + output tokens
    Tokens,
    /// number of agent turns
    Messages,
    Usd,
    Credits,
    Requests,
}

impl QuotaUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            QuotaUnit::Tokens => "tokens",
            QuotaUnit::Messages => "messages",
            QuotaUnit::Usd => "usd",
            QuotaUnit::Credits => "credits",
            QuotaUnit::Requests => "requests",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "messages" => QuotaUnit::Messages,
            "usd" => QuotaUnit::Usd,
            "credits" => QuotaUnit::Credits,
            "requests" => QuotaUnit::Requests,
            _ => QuotaUnit::Tokens,
        }
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Provider {
    pub id: String,
    pub agent: AgentKind,
    pub label: String,
    pub plan: Option<String>,
    pub window_kind: WindowKind,
    pub limit_value: Option<f64>,
    pub unit: QuotaUnit,
    /// Alert threshold as a ratio (0.8 = 80 %).
    pub alert_pct: f64,
    pub sort_order: i32,
    #[ts(type = "number")]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderUsage {
    pub provider: Provider,
    /// Consumption in the provider's unit within the current window.
    pub used: f64,
    /// `used / limit`, when a limit is configured.
    pub ratio: Option<f64>,
    /// When the oldest usage leaves the rolling window (Unix ms).
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
    /// Start of the counted window (Unix ms).
    #[ts(type = "number")]
    pub window_start: i64,
    /// Utilization reported by the provider itself (e.g. Claude subscription windows), when known. With several
    /// quota groups, the most used one (alert level of the card).
    pub live: Option<LiveQuota>,
    /// Every quota group of this window, in the provider's order, when it reports several (Antigravity:
    /// « Gemini Models », « Claude and GPT models »…). Empty otherwise.
    pub groups: Vec<LiveQuota>,
}

/// Provider-reported usage of a subscription window.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LiveQuota {
    /// 0–1.
    pub utilization: f64,
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
    /// When the agent last reported it (Unix ms).
    #[ts(type = "number")]
    pub reported_at: i64,
    /// Quota group (Antigravity: « Gemini Models »…; Claude: « Opus » for a model-specific weekly limit).
    pub group: Option<String>,
}

/// Claude Code reports `five_hour` / `seven_day` windows in `rate_limit_event`.
/// A subscription window as last reported by an agent.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LiveWindow {
    /// `five_hour`, `seven_day`, `thirty_day`, `<n>_min`.
    pub window: String,
    /// 0–1.
    pub utilization: f64,
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
    /// Quota group when the provider has several (Antigravity: « Gemini Models », « Claude and GPT models »…).
    pub group: Option<String>,
    /// Model names sharing this group's quota (match a model label by prefix).
    pub models: Vec<String>,
}

/// Save the windows an agent just reported (replaces the previous report).
pub fn store_live_windows(
    conn: &Connection,
    agent: AgentKind,
    windows: &[crate::agents::RateLimitWindow],
    now: i64,
) -> AppResult<()> {
    let value = serde_json::json!({
        "updatedAt": now,
        "windows": windows.iter().map(|w| serde_json::json!({
            "window": w.window, "utilization": w.utilization, "resetsAt": w.resets_at,
            "group": w.group, "models": w.models,
        })).collect::<Vec<_>>(),
    });
    crate::db::settings::set(conn, &crate::db::settings::rate_limits_key(agent), &value)
}

/// Every window an agent reported (chat header: 5 h and weekly quotas of the current provider).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentLiveQuotas {
    pub agent: AgentKind,
    #[ts(type = "number")]
    pub reported_at: i64,
    pub windows: Vec<LiveWindow>,
}

/// One stored window as it stands at `now`: once its reset time has passed, the window started over — 0 % until
/// the agent reports again, never the utilization of a window that no longer exists.
fn stored_window(w: &serde_json::Value, now: i64) -> Option<LiveWindow> {
    let mut window = LiveWindow {
        window: w.get("window")?.as_str()?.to_string(),
        utilization: w.get("utilization")?.as_f64()?,
        resets_at: w.get("resetsAt").and_then(serde_json::Value::as_i64),
        group: w.get("group").and_then(serde_json::Value::as_str).map(str::to_string),
        models: w
            .get("models")
            .and_then(serde_json::Value::as_array)
            .map(|ms| ms.iter().filter_map(|m| m.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
    };
    if window.resets_at.is_some_and(|at| at <= now) {
        window.utilization = 0.0;
        window.resets_at = None;
    }
    Some(window)
}

/// The windows an agent last reported (as they stand at `now`) and when it reported them.
fn stored_windows(conn: &Connection, agent: AgentKind, now: i64) -> AppResult<Option<(i64, Vec<LiveWindow>)>> {
    let Some(stored) = crate::db::settings::get(conn, &crate::db::settings::rate_limits_key(agent))? else {
        return Ok(None);
    };
    let windows: Vec<LiveWindow> = stored
        .get("windows")
        .and_then(serde_json::Value::as_array)
        .map(|ws| ws.iter().filter_map(|w| stored_window(w, now)).collect())
        .unwrap_or_default();
    if windows.is_empty() {
        return Ok(None);
    }
    let reported_at = stored.get("updatedAt").and_then(serde_json::Value::as_i64).unwrap_or(0);
    Ok(Some((reported_at, windows)))
}

/// When the agent last reported its windows (0 if never).
pub fn live_reported_at(conn: &Connection, agent: AgentKind) -> AppResult<i64> {
    Ok(crate::db::settings::get(conn, &crate::db::settings::rate_limits_key(agent))?
        .and_then(|s| s.get("updatedAt").and_then(serde_json::Value::as_i64))
        .unwrap_or(0))
}

pub fn live_quotas(conn: &Connection, now: i64) -> AppResult<Vec<AgentLiveQuotas>> {
    let mut out = Vec::new();
    for agent in [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Antigravity] {
        if let Some((reported_at, windows)) = stored_windows(conn, agent, now)? {
            out.push(AgentLiveQuotas { agent, reported_at, windows });
        }
    }
    Ok(out)
}

/// Card kind of a reported window name.
fn window_kind(window: &str) -> Option<WindowKind> {
    match window {
        "five_hour" => Some(WindowKind::Rolling5h),
        "seven_day" => Some(WindowKind::Weekly),
        "thirty_day" => Some(WindowKind::Monthly),
        _ => None,
    }
}

fn live_quota_from(
    stored: Option<&(i64, Vec<LiveWindow>)>,
    provider: &Provider,
) -> (Option<LiveQuota>, Vec<LiveQuota>) {
    let Some((reported_at, windows)) = stored else {
        return (None, Vec::new());
    };
    let all: Vec<LiveQuota> = windows
        .iter()
        .filter(|w| window_kind(&w.window) == Some(provider.window_kind))
        .map(|w| LiveQuota {
            utilization: w.utilization,
            resets_at: w.resets_at,
            reported_at: *reported_at,
            group: w.group.clone(),
        })
        .collect();
    let most_used = all.iter().max_by(|a, b| a.utilization.total_cmp(&b.utilization)).cloned();
    let groups = if all.len() > 1 { all } else { Vec::new() };
    (most_used, groups)
}

/// Editable fields of a provider card.
#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderUpdate {
    pub id: String,
    pub label: String,
    pub plan: Option<String>,
    pub window_kind: WindowKind,
    pub limit_value: Option<f64>,
    pub unit: QuotaUnit,
    pub alert_pct: f64,
}

const SELECT: &str = "SELECT id, agent, label, plan, window_kind, limit_value, unit, alert_pct, sort_order, created_at
                      FROM providers";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Provider> {
    Ok(Provider {
        id: row.get(0)?,
        agent: row.get(1)?,
        label: row.get(2)?,
        plan: row.get(3)?,
        window_kind: WindowKind::parse(&row.get::<_, String>(4)?),
        limit_value: row.get(5)?,
        unit: QuotaUnit::parse(&row.get::<_, String>(6)?),
        alert_pct: row.get(7)?,
        sort_order: row.get(8)?,
        created_at: row.get(9)?,
    })
}

pub fn list(conn: &Connection) -> AppResult<Vec<Provider>> {
    let mut stmt = conn.prepare_cached(&format!("{SELECT} ORDER BY sort_order, label"))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Option<Provider>> {
    let mut stmt = conn.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?;
    Ok(stmt.query_row([id], from_row).optional()?)
}

pub fn usage(conn: &Connection, provider: Provider, now: i64) -> AppResult<ProviderUsage> {
    let stored = stored_windows(conn, provider.agent, now)?;
    usage_with_windows(conn, provider, now, stored.as_ref())
}

fn usage_with_windows(
    conn: &Connection,
    provider: Provider,
    now: i64,
    stored: Option<&(i64, Vec<LiveWindow>)>,
) -> AppResult<ProviderUsage> {
    let window_start = match provider.window_kind.duration_ms() {
        Some(len) => now - len,
        None if provider.window_kind == WindowKind::Credits => provider.created_at,
        None => 0,
    };

    let mut stmt = conn.prepare_cached(
        "SELECT COALESCE(SUM(input_tokens + output_tokens), 0),
                COALESCE(SUM(cost_usd), 0.0),
                COUNT(*),
                MIN(ts)
         FROM usage_effective
         WHERE agent = ?1 AND ts >= ?2",
    )?;
    let (tokens, cost, turns, oldest): (i64, f64, i64, Option<i64>) =
        stmt.query_row(params![provider.agent, window_start], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;

    let used = match provider.unit {
        QuotaUnit::Tokens => tokens as f64,
        QuotaUnit::Usd | QuotaUnit::Credits => cost,
        QuotaUnit::Messages | QuotaUnit::Requests => turns as f64,
    };
    let ratio = provider.limit_value.filter(|limit| *limit > 0.0).map(|limit| used / limit);
    let resets_at = match (provider.window_kind.duration_ms(), oldest) {
        (Some(len), Some(oldest)) => Some(oldest + len),
        _ => None,
    };

    let (live, groups) = live_quota_from(stored, &provider);
    Ok(ProviderUsage { provider, used, ratio, resets_at, window_start, live, groups })
}

fn reported_kinds_from(windows: &[LiveWindow]) -> Vec<WindowKind> {
    let mut kinds = Vec::new();
    for kind in windows.iter().filter_map(|w| window_kind(&w.window)) {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

fn agent_rank(agent: AgentKind) -> usize {
    AgentKind::ALL.iter().position(|a| *a == agent).unwrap_or(usize::MAX)
}

fn window_rank(kind: WindowKind) -> usize {
    [WindowKind::Rolling5h, WindowKind::Weekly, WindowKind::Monthly, WindowKind::Credits, WindowKind::None]
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(usize::MAX)
}

/// Quota cards that follow each subscription: once an agent reported its windows, its cards are exactly those
/// windows (missing ones are created, configurable like the others; the others are hidden, not deleted).
/// Agents that reported nothing keep their configured cards.
pub fn list_with_usage(conn: &Connection, now: i64) -> AppResult<Vec<ProviderUsage>> {
    let mut providers = list(conn)?;
    let mut cached_windows: HashMap<AgentKind, (i64, Vec<LiveWindow>)> = HashMap::new();
    let mut reported: HashMap<AgentKind, Vec<WindowKind>> = HashMap::new();
    for agent in [AgentKind::ClaudeCode, AgentKind::Antigravity, AgentKind::Codex] {
        let Some(stored) = stored_windows(conn, agent, now)? else {
            continue;
        };
        let kinds = reported_kinds_from(&stored.1);
        cached_windows.insert(agent, stored);
        if kinds.is_empty() {
            continue;
        }
        for kind in &kinds {
            if !providers.iter().any(|p| p.agent == agent && p.window_kind == *kind) {
                let id = format!("{}-{}", agent.as_str(), kind.as_str());
                let label = match agent {
                    AgentKind::ClaudeCode => "Claude Code",
                    AgentKind::Antigravity => "Antigravity",
                    AgentKind::Codex => "Codex",
                    AgentKind::Generic => "CLI",
                };
                conn.execute(
                    "INSERT OR IGNORE INTO providers
                         (id, agent, label, plan, window_kind, limit_value, unit, alert_pct, sort_order, created_at, updated_at)
                     VALUES (?1, ?2, ?3, NULL, ?4, NULL, 'tokens', 0.8, ?5, ?6, ?6)",
                    params![id, agent.as_str(), label, kind.as_str(), (agent_rank(agent) * 10 + window_rank(*kind)) as i64, now],
                )?;
                if let Some(p) = get(conn, &id)? {
                    providers.push(p);
                }
            }
        }
        reported.insert(agent, kinds);
    }
    providers.retain(|p| reported.get(&p.agent).is_none_or(|kinds| kinds.contains(&p.window_kind)));
    providers.sort_by_key(|p| (agent_rank(p.agent), window_rank(p.window_kind), p.sort_order));
    providers
        .into_iter()
        .map(|p| {
            let stored = cached_windows.get(&p.agent);
            usage_with_windows(conn, p, now, stored)
        })
        .collect()
}

pub fn update(conn: &Connection, input: &ProviderUpdate, now: i64) -> AppResult<()> {
    if input.label.trim().is_empty() {
        return Err(AppError::Invalid(crate::tr!("le nom est requis", "the name is required")));
    }
    if !(0.0..=1.0).contains(&input.alert_pct) {
        return Err(AppError::Invalid(crate::tr!(
            "le seuil d'alerte doit être entre 0 et 100 %",
            "the alert threshold must be between 0 and 100%"
        )));
    }
    if input.limit_value.is_some_and(|l| !l.is_finite() || l < 0.0) {
        return Err(AppError::Invalid(crate::tr!("la limite doit être positive", "the limit must be positive")));
    }
    let changed = conn.execute(
        "UPDATE providers
         SET label = ?2, plan = ?3, window_kind = ?4, limit_value = ?5, unit = ?6, alert_pct = ?7, updated_at = ?8
         WHERE id = ?1",
        params![
            input.id,
            input.label.trim(),
            input.plan.as_deref().map(str::trim).filter(|p| !p.is_empty()),
            input.window_kind.as_str(),
            input.limit_value,
            input.unit.as_str(),
            input.alert_pct,
            now,
        ],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("provider {}", input.id)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn insert_usage(conn: &Connection, agent: &str, input: i64, output: i64, ts: i64) {
        conn.execute(
            "INSERT INTO token_usage (agent, input_tokens, output_tokens, cost_usd, ts) VALUES (?1, ?2, ?3, 0.5, ?4)",
            params![agent, input, output, ts],
        )
        .unwrap();
    }

    fn window(name: &str, utilization: f64, group: Option<&str>) -> crate::agents::RateLimitWindow {
        crate::agents::RateLimitWindow {
            window: name.into(),
            utilization,
            resets_at: Some(200 * DAY_MS),
            group: group.map(str::to_string),
            models: Vec::new(),
        }
    }

    #[tokio::test]
    async fn cards_follow_the_reported_subscription() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            let now = 100 * DAY_MS;
            let kinds = |cards: &[ProviderUsage], agent: AgentKind| -> Vec<WindowKind> {
                cards.iter().filter(|c| c.provider.agent == agent).map(|c| c.provider.window_kind).collect()
            };
            // Nothing reported: the configured cards.
            let cards = list_with_usage(conn, now)?;
            assert_eq!(kinds(&cards, AgentKind::Codex), [WindowKind::Weekly]);

            // Codex without a subscription: a 30-day window only.
            store_live_windows(conn, AgentKind::Codex, &[window("thirty_day", 0.25, None)], now)?;
            // Antigravity Plus: weekly buckets only (two groups: the most used one is shown).
            store_live_windows(
                conn,
                AgentKind::Antigravity,
                &[
                    window("seven_day", 0.1, Some("Gemini Models")),
                    window("seven_day", 0.4, Some("Claude and GPT models")),
                ],
                now,
            )?;
            let cards = list_with_usage(conn, now)?;
            assert_eq!(kinds(&cards, AgentKind::Codex), [WindowKind::Monthly]);
            let codex = cards.iter().find(|c| c.provider.agent == AgentKind::Codex).unwrap();
            assert_eq!(codex.live.as_ref().map(|l| l.utilization), Some(0.25));
            assert_eq!(kinds(&cards, AgentKind::Antigravity), [WindowKind::Weekly]);
            let agy = cards.iter().find(|c| c.provider.agent == AgentKind::Antigravity).unwrap();
            assert_eq!(agy.live.as_ref().and_then(|l| l.group.as_deref()), Some("Claude and GPT models"));
            // Every group gets its bar, in the order the provider gave them.
            let groups: Vec<_> = agy.groups.iter().map(|g| (g.group.as_deref(), g.utilization)).collect();
            assert_eq!(groups, [(Some("Gemini Models"), 0.1), (Some("Claude and GPT models"), 0.4)]);
            assert!(codex.groups.is_empty(), "a single window has no group list");

            // Antigravity Pro: 5 h + weekly, in that order.
            store_live_windows(
                conn,
                AgentKind::Antigravity,
                &[window("seven_day", 0.1, Some("Gemini Models")), window("five_hour", 0.02, Some("Gemini Models"))],
                now,
            )?;
            let cards = list_with_usage(conn, now)?;
            assert_eq!(kinds(&cards, AgentKind::Antigravity), [WindowKind::Rolling5h, WindowKind::Weekly]);
            // Claude reported nothing: its two configured cards stay.
            assert_eq!(kinds(&cards, AgentKind::ClaudeCode), [WindowKind::Rolling5h, WindowKind::Weekly]);

            // Once a window's reset time has passed, it started over: 0 %, no stale utilization.
            let later = 300 * DAY_MS;
            let cards = list_with_usage(conn, later)?;
            let weekly = cards
                .iter()
                .find(|c| c.provider.agent == AgentKind::Antigravity && c.provider.window_kind == WindowKind::Weekly)
                .unwrap();
            let live = weekly.live.as_ref().unwrap();
            assert_eq!((live.utilization, live.resets_at), (0.0, None));
            let all = live_quotas(conn, later)?;
            assert!(all.iter().flat_map(|q| &q.windows).all(|w| w.utilization == 0.0));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn default_cards_and_rolling_window() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            let now = 100 * DAY_MS;
            insert_usage(conn, "claude_code", 1000, 500, now - HOUR_MS); // in 5h window
            insert_usage(conn, "claude_code", 4000, 0, now - 6 * HOUR_MS); // weekly only
            insert_usage(conn, "codex", 99, 1, now - HOUR_MS); // other agent

            let cards = list_with_usage(conn, now)?;
            assert_eq!(cards.len(), 4);
            let five_h = cards.iter().find(|c| c.provider.id == "claude-5h").unwrap();
            assert_eq!(five_h.used, 1500.0);
            assert_eq!(five_h.ratio, None, "no limit configured yet");
            assert_eq!(five_h.resets_at, Some(now - HOUR_MS + 5 * HOUR_MS));
            let weekly = cards.iter().find(|c| c.provider.id == "claude-weekly").unwrap();
            assert_eq!(weekly.used, 5500.0);

            update(
                conn,
                &ProviderUpdate {
                    id: "claude-5h".into(),
                    label: "Claude Max".into(),
                    plan: Some("Max 5x".into()),
                    window_kind: WindowKind::Rolling5h,
                    limit_value: Some(3000.0),
                    unit: QuotaUnit::Tokens,
                    alert_pct: 0.8,
                },
                now,
            )?;
            let card = usage(conn, get(conn, "claude-5h")?.unwrap(), now)?;
            assert_eq!(card.ratio, Some(0.5));
            assert_eq!(card.provider.label, "Claude Max");

            let messages = ProviderUpdate {
                id: "codex".into(),
                label: "Codex".into(),
                plan: None,
                window_kind: WindowKind::Weekly,
                limit_value: Some(10.0),
                unit: QuotaUnit::Messages,
                alert_pct: 0.9,
            };
            update(conn, &messages, now)?;
            assert_eq!(usage(conn, get(conn, "codex")?.unwrap(), now)?.used, 1.0);

            let bad = ProviderUpdate { alert_pct: 2.0, ..messages };
            assert!(update(conn, &bad, now).is_err());

            assert!(usage(conn, get(conn, "claude-weekly")?.unwrap(), now)?.live.is_none());
            crate::db::settings::set(
                conn,
                crate::db::settings::CLAUDE_RATE_LIMITS,
                &serde_json::json!({"updatedAt": 5, "windows": [
                    {"window": "five_hour", "utilization": 0.55, "resetsAt": 99},
                    {"window": "seven_day", "utilization": 0.15, "resetsAt": null}
                ]}),
            )?;
            let weekly = usage(conn, get(conn, "claude-weekly")?.unwrap(), now)?.live.unwrap();
            assert_eq!((weekly.utilization, weekly.resets_at, weekly.reported_at), (0.15, None, 5));
            assert!(usage(conn, get(conn, "codex")?.unwrap(), now)?.live.is_none());
            let all = live_quotas(conn, now)?;
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].windows.len(), 2);
            // The 5-hour window reset at 99 ms: it shows 0 %, not the 55 % reported before.
            assert_eq!(all[0].windows[0].utilization, 0.0);
            Ok(())
        })
        .await
        .unwrap();
    }
}
