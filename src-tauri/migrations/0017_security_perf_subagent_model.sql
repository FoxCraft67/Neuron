-- Security, performance & sub-agent model support (v17).
-- 1. Sliding expiration and host-enforced read-only flag on cross-device workspace grants.
ALTER TABLE workspace_grants ADD COLUMN expires_at INTEGER;
ALTER TABLE workspace_grants ADD COLUMN read_only INTEGER NOT NULL DEFAULT 0;

-- 2. Model used by each sub-agent node (Claude, Antigravity, external CLIs).
ALTER TABLE thread_subagents ADD COLUMN model TEXT;

-- 3. Drop redundant index (duplicates UNIQUE (thread_id, seq) on messages) and index FK tool_calls(message_id).
DROP INDEX IF EXISTS idx_messages_thread_seq;
CREATE INDEX IF NOT EXISTS idx_tool_calls_message ON tool_calls(message_id);
