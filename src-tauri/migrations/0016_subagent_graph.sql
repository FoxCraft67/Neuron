-- Sub-agent graph nodes per thread (for the Agents view, live and from history).
CREATE TABLE thread_subagents (
    thread_id        TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    node_id          TEXT NOT NULL,
    parent_node_id   TEXT,
    source           TEXT NOT NULL DEFAULT 'task',
    agent            TEXT,
    role             TEXT NOT NULL DEFAULT '',
    subagent_type    TEXT,
    status           TEXT NOT NULL DEFAULT 'running',
    prompt           TEXT,
    output           TEXT,
    command          TEXT,
    tool_uses        INTEGER,
    tokens           INTEGER,
    last_tool        TEXT,
    message_count    INTEGER NOT NULL DEFAULT 1,
    started_at       INTEGER NOT NULL,
    ended_at         INTEGER,
    updated_at       INTEGER NOT NULL,
    PRIMARY KEY (thread_id, node_id)
);
CREATE INDEX idx_thread_subagents_thread ON thread_subagents(thread_id, started_at);
