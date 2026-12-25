//! Who speaks next in a group chat. Pure state machine: no I/O, no clock (see the tests for the rules).
//!
//! - A user message wakes the agents it is for (all, unless it mentions some) and resets the turn counters.
//! - Once every agent asked has answered, each one gets the others' answers, once.
//! - After that, an agent only takes a turn when it is mentioned, given a task, or still owns an unfinished task.
//! - An agent out of turns waits: the group pauses when nobody else can go on.

/// Why a participant must take a turn. Stored in `group_members.wake` (0: nothing to do).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// Messages it hasn't read.
    News,
    /// It owns an unfinished task.
    Task,
    /// The user resumes a paused, stopped or failed agent.
    Resume,
}

impl Wake {
    pub fn to_db(wake: Option<Wake>) -> u8 {
        match wake {
            None => 0,
            Some(Wake::News) => 1,
            Some(Wake::Task) => 2,
            Some(Wake::Resume) => 3,
        }
    }

    pub fn from_db(value: u8) -> Option<Wake> {
        match value {
            1 => Some(Wake::News),
            2 => Some(Wake::Task),
            3 => Some(Wake::Resume),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Member {
    pub id: String,
    pub handle: String,
    /// Last group message handed to it.
    pub seen: i64,
    /// The same before its current turn.
    seen_before: Option<i64>,
    /// Last group message written by someone else.
    pub last_other: i64,
    pub turns: u32,
    pub wake: Option<Wake>,
    pub running: bool,
    /// Failed or stopped: left alone until the user speaks or resumes it.
    pub benched: bool,
    /// Asked by the current user message.
    asked: bool,
    /// Asked, and hasn't answered yet.
    answering: bool,
}

impl Member {
    pub fn new(id: String, handle: String) -> Self {
        Self {
            id,
            handle,
            seen: 0,
            seen_before: None,
            last_other: 0,
            turns: 0,
            wake: None,
            running: false,
            benched: false,
            asked: false,
            answering: false,
        }
    }

    fn has_news(&self) -> bool {
        self.last_other > self.seen
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnd {
    Answered,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// These participants take a turn now.
    Start(Vec<(String, Wake)>),
    /// Agents are at work, nobody else to start.
    Working,
    /// Everyone still wanted is out of turns.
    Paused,
    /// Nothing left to do.
    Settled,
}

#[derive(Debug, Clone)]
pub struct Schedule {
    pub members: Vec<Member>,
    pub max_turns: u32,
    /// Position of the user message being answered.
    pub round_seq: i64,
    /// First answers were passed around.
    shared: bool,
    /// Stopped by the user, or not resumed since Neuron started: nobody starts by itself.
    pub held: bool,
}

impl Schedule {
    pub fn new(members: Vec<Member>, max_turns: u32) -> Self {
        Self { members, max_turns, round_seq: 0, shared: true, held: true }
    }

    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    fn member_mut(&mut self, id: &str) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.id == id)
    }

    pub fn running(&self) -> usize {
        self.members.iter().filter(|m| m.running).count()
    }

    /// A message of the user at `seq`, for `targets` (empty: everyone).
    pub fn user_message(&mut self, seq: i64, targets: &[String]) {
        self.held = false;
        self.round_seq = seq;
        for m in &mut self.members {
            m.last_other = seq;
            m.turns = 0;
            m.benched = false;
            m.asked = targets.is_empty() || targets.contains(&m.id);
            m.answering = m.asked;
            m.wake = m.asked.then_some(Wake::News);
        }
        self.shared = self.members.iter().filter(|m| m.asked).count() < 2;
    }

    /// A message of a participant (`None`: Neuron itself), waking those it mentions.
    pub fn post(&mut self, seq: i64, author: Option<&str>, mentions: &[String]) {
        for m in self.members.iter_mut().filter(|m| Some(m.id.as_str()) != author) {
            m.last_other = seq;
            if mentions.contains(&m.id) {
                m.wake = m.wake.or(Some(Wake::News));
            }
        }
    }

    /// A colleague gave it a task.
    pub fn assigned(&mut self, id: &str) {
        if let Some(m) = self.member_mut(id) {
            m.wake = m.wake.or(Some(Wake::Task));
        }
    }

    /// The participant takes its turn, with every message up to `latest`.
    pub fn started(&mut self, id: &str, latest: i64) {
        if let Some(m) = self.member_mut(id) {
            m.running = true;
            m.turns += 1;
            m.wake = None;
            m.seen_before = Some(std::mem::replace(&mut m.seen, latest));
        }
    }

    /// Its turn failed before the agent did anything: what it was handed is handed again when it resumes.
    pub fn unread(&mut self, id: &str) {
        if let Some(m) = self.member_mut(id)
            && let Some(before) = m.seen_before.take()
        {
            m.seen = before;
        }
    }

    /// Its agent started working by itself (a background task ended…).
    pub fn self_started(&mut self, id: &str) {
        if let Some(m) = self.member_mut(id) {
            m.running = true;
        }
    }

    pub fn ended(&mut self, id: &str, end: TurnEnd) {
        let round = self.round_seq;
        if let Some(m) = self.member_mut(id) {
            m.running = false;
            // The end of a turn started before the user's message answers something else.
            if end != TurnEnd::Answered || m.seen >= round {
                m.answering = false;
            }
            if end != TurnEnd::Answered {
                m.benched = true;
                m.wake = None;
            }
        }
        if !self.shared && !self.members.iter().any(|m| m.answering) {
            self.shared = true;
            for m in self.members.iter_mut().filter(|m| m.asked && m.has_news()) {
                m.wake = m.wake.or(Some(Wake::News));
            }
        }
    }

    pub fn stop_all(&mut self) {
        self.held = true;
        self.shared = true;
        for m in &mut self.members {
            m.wake = None;
            m.answering = false;
        }
    }

    /// The user resumes the group, or only `id`.
    pub fn resume(&mut self, id: Option<&str>) {
        // Only that one: whatever waited since a stop stays put.
        if id.is_some() && self.held {
            for m in &mut self.members {
                m.wake = None;
            }
        }
        self.held = false;
        let everyone_idle = self.members.iter().all(|m| m.wake.is_none() && !m.benched && !m.has_news());
        for m in &mut self.members {
            if id.is_some_and(|id| id != m.id) {
                continue;
            }
            m.turns = 0;
            if id.is_some() || m.benched || everyone_idle {
                m.wake = Some(Wake::Resume);
            } else if m.has_news() {
                m.wake = m.wake.or(Some(Wake::News));
            }
            m.benched = false;
        }
    }

    /// What to do now. `task_owners`: participants with an unfinished task they weren't reminded of.
    pub fn next(&mut self, task_owners: &[String]) -> Step {
        if self.held {
            return if self.running() > 0 { Step::Working } else { Step::Settled };
        }
        for m in &mut self.members {
            if m.benched || (m.wake == Some(Wake::News) && !m.has_news()) {
                m.wake = None;
            }
        }
        if self.running() == 0 && self.members.iter().all(|m| m.wake.is_none()) {
            for m in self.members.iter_mut().filter(|m| !m.benched && task_owners.contains(&m.id)) {
                m.wake = Some(Wake::Task);
            }
        }
        let max = self.max_turns;
        let ready: Vec<_> = self
            .members
            .iter()
            .filter(|m| !m.running && m.turns < max)
            .filter_map(|m| m.wake.map(|w| (m.id.clone(), w)))
            .collect();
        if !ready.is_empty() {
            Step::Start(ready)
        } else if self.running() > 0 {
            Step::Working
        } else if self.members.iter().any(|m| m.wake.is_some()) {
            Step::Paused
        } else {
            Step::Settled
        }
    }
}

/// Participants mentioned in `text` (`@Codex`, `@all`), given `(id, handle)` pairs. Case-insensitive; the usual names
/// of the models are accepted too.
pub fn mentions(text: &str, members: &[(String, String)]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut before: Option<char> = None;
    for (i, c) in text.char_indices() {
        let prev = before.replace(c);
        if c != '@' || prev.is_some_and(|p| p.is_alphanumeric() || p == '`' || p == '/') {
            continue;
        }
        let word: String =
            text[i + 1..].chars().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).collect();
        // `@types/node`, `@name.com`: not a mention.
        let mut after = text[i + 1 + word.len()..].chars();
        match after.next() {
            Some('/') => continue,
            Some('.') if after.next().is_some_and(char::is_alphanumeric) => continue,
            _ => {}
        }
        let name = word.trim_end_matches(['-', '_']).to_lowercase();
        let everyone = matches!(name.as_str(), "all" | "tous" | "everyone" | "everybody");
        let name = match name.as_str() {
            "gemini" => "antigravity",
            "chatgpt" | "gpt" => "codex",
            other => other,
        };
        for (id, handle) in members {
            if (everyone || handle.to_lowercase() == name) && !found.contains(id) {
                found.push(id.clone());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trio(max: u32) -> Schedule {
        let m = |id: &str| Member::new(id.into(), id.to_uppercase());
        Schedule::new(vec![m("a"), m("b"), m("c")], max)
    }

    fn started(step: Step) -> Vec<String> {
        match step {
            Step::Start(list) => list.into_iter().map(|(id, _)| id).collect(),
            other => panic!("expected a start, got {other:?}"),
        }
    }

    /// Runs `next` and starts whoever it returns.
    fn go(s: &mut Schedule, latest: i64) -> Vec<String> {
        let ids = started(s.next(&[]));
        for id in &ids {
            s.started(id, latest);
        }
        ids
    }

    #[test]
    fn everyone_answers_then_reads_the_others_once() {
        let mut s = trio(6);
        s.user_message(1, &[]);
        assert_eq!(go(&mut s, 1), ["a", "b", "c"]);
        s.post(2, Some("a"), &[]);
        s.ended("a", TurnEnd::Answered);
        assert_eq!(s.next(&[]), Step::Working, "the first answers are shared together");
        s.post(3, Some("b"), &[]);
        s.ended("b", TurnEnd::Answered);
        s.post(4, Some("c"), &[]);
        s.ended("c", TurnEnd::Answered);
        assert_eq!(go(&mut s, 4), ["a", "b", "c"]);
        // Nothing to add from anyone: the group is done.
        for id in ["a", "b", "c"] {
            s.ended(id, TurnEnd::Answered);
        }
        assert_eq!(s.next(&[]), Step::Settled);
    }

    #[test]
    fn a_plain_message_wakes_nobody_after_the_first_exchange_but_a_mention_does() {
        let mut s = trio(6);
        s.user_message(1, &["a".into()]);
        assert_eq!(go(&mut s, 1), ["a"], "only the mentioned one, and no exchange to share");
        s.post(2, Some("a"), &[]);
        s.ended("a", TurnEnd::Answered);
        assert_eq!(s.next(&[]), Step::Settled);

        s.user_message(3, &["a".into()]);
        go(&mut s, 3);
        s.post(4, Some("a"), &["b".into()]);
        assert_eq!(go(&mut s, 4), ["b"], "without waiting for a to finish");
        s.ended("a", TurnEnd::Answered);
        s.ended("b", TurnEnd::Answered);
        assert_eq!(s.next(&[]), Step::Settled);
    }

    #[test]
    fn a_busy_agent_reads_the_new_message_at_the_end_of_its_turn() {
        let mut s = trio(6);
        s.user_message(1, &[]);
        go(&mut s, 1);
        s.user_message(2, &[]);
        assert_eq!(s.next(&[]), Step::Working);
        s.ended("a", TurnEnd::Answered);
        assert_eq!(go(&mut s, 2), ["a"], "its previous turn did not answer the new message");
        s.ended("b", TurnEnd::Answered);
        s.ended("c", TurnEnd::Answered);
        assert_eq!(go(&mut s, 2), ["b", "c"]);
    }

    #[test]
    fn the_turn_limit_pauses_and_resume_goes_on() {
        let mut s = trio(1);
        s.user_message(1, &[]);
        go(&mut s, 1);
        for (seq, id) in [(2, "a"), (3, "b"), (4, "c")] {
            s.post(seq, Some(id), &[]);
            s.ended(id, TurnEnd::Answered);
        }
        assert_eq!(s.next(&[]), Step::Paused);
        s.resume(None);
        assert_eq!(go(&mut s, 4), ["a", "b", "c"]);
    }

    #[test]
    fn a_failed_agent_is_left_alone_and_the_others_go_on() {
        let mut s = trio(6);
        s.user_message(1, &[]);
        go(&mut s, 1);
        s.ended("a", TurnEnd::Failed);
        s.post(2, Some("b"), &["a".into()]);
        s.ended("b", TurnEnd::Answered);
        s.post(3, Some("c"), &[]);
        s.ended("c", TurnEnd::Answered);
        assert_eq!(go(&mut s, 3), ["b", "c"]);
        s.ended("b", TurnEnd::Answered);
        s.ended("c", TurnEnd::Answered);
        assert_eq!(s.next(&["a".into()]), Step::Settled, "its tasks do not wake it either");
        s.resume(Some("a"));
        assert_eq!(s.next(&[]), Step::Start(vec![("a".into(), Wake::Resume)]));
    }

    #[test]
    fn stop_holds_everyone_until_the_user_speaks() {
        let mut s = trio(6);
        s.user_message(1, &[]);
        go(&mut s, 1);
        s.stop_all();
        s.post(2, Some("a"), &["b".into()]);
        assert_eq!(s.next(&[]), Step::Working);
        for id in ["a", "b", "c"] {
            s.ended(id, TurnEnd::Stopped);
        }
        assert_eq!(s.next(&["a".into()]), Step::Settled);
        s.user_message(3, &[]);
        assert_eq!(started(s.next(&[])).len(), 3);
    }

    #[test]
    fn unfinished_tasks_wake_their_owner_when_the_group_is_quiet() {
        let mut s = trio(6);
        s.user_message(1, &["a".into()]);
        go(&mut s, 1);
        assert_eq!(s.next(&["b".into()]), Step::Working);
        s.ended("a", TurnEnd::Answered);
        assert_eq!(s.next(&["b".into()]), Step::Start(vec![("b".into(), Wake::Task)]));
        s.assigned("c");
        assert_eq!(started(s.next(&[])), ["b", "c"]);
    }

    #[test]
    fn resume_after_a_restart_wakes_interrupted_agents_or_everyone() {
        let mut s = trio(6);
        s.members[1].wake = Some(Wake::Resume);
        assert_eq!(s.next(&[]), Step::Settled, "nothing starts by itself after a restart");
        s.resume(None);
        assert_eq!(started(s.next(&[])), ["b"]);
        let mut s = trio(6);
        s.resume(None);
        assert_eq!(started(s.next(&[])).len(), 3);
    }

    #[test]
    fn reads_mentions() {
        let members = [("a", "Claude"), ("b", "Claude-2"), ("c", "Codex"), ("d", "Antigravity")]
            .map(|(i, h)| (i.to_string(), h.to_string()));
        let m = |t: &str| mentions(t, &members);
        assert_eq!(m("@claude, tu peux relire ?"), ["a"]);
        assert_eq!(m("Vois avec @Claude-2 et @chatgpt."), ["b", "c"]);
        assert_eq!(m("@Gemini"), ["d"]);
        assert_eq!(m("@tous on y va").len(), 4);
        assert!(m("npm i @codex/sdk, moi@codex.fr, `@claude`, @types/node, @codex.com").is_empty());
    }
}
