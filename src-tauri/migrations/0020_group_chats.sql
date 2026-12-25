-- Group chats: several agents in one conversation. The group is a thread; so is each participant (hidden from every
-- list), which keeps its own CLI session, tool calls, usage and approvals.
ALTER TABLE threads ADD COLUMN group_id TEXT REFERENCES threads(id) ON DELETE CASCADE;
CREATE INDEX idx_threads_group ON threads(group_id) WHERE group_id IS NOT NULL;

-- phase: idle | running | paused | done | stopped
-- round_seq: seq of the user message being answered.
CREATE TABLE group_chats (
    thread_id   TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    max_turns   INTEGER NOT NULL,
    phase       TEXT NOT NULL DEFAULT 'idle',
    round_seq   INTEGER NOT NULL DEFAULT 0
);

-- seen_seq: last group message handed to this participant. published_seq: last message of the participant's own
-- thread already published to the group. wake: why it must take a turn (see `group::Wake`), 0 = nothing to do.
CREATE TABLE group_members (
    thread_id       TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    group_id        TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    position        INTEGER NOT NULL,
    handle          TEXT NOT NULL,
    seen_seq        INTEGER NOT NULL DEFAULT 0,
    published_seq   INTEGER NOT NULL DEFAULT 0,
    turns           INTEGER NOT NULL DEFAULT 0,
    wake            INTEGER NOT NULL DEFAULT 0,
    UNIQUE (group_id, handle)
);

-- status: open | doing | done. owner: participant's thread id.
CREATE TABLE group_tasks (
    group_id    TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    n           INTEGER NOT NULL,
    title       TEXT NOT NULL,
    owner       TEXT,
    status      TEXT NOT NULL DEFAULT 'open',
    files_json  TEXT NOT NULL DEFAULT '[]',
    nudged      INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (group_id, n)
);
