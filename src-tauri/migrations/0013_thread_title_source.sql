-- Where a chat's title comes from: 'prompt' (first line of the first message, replaced by the agent's title at the
-- end of the first turn), 'agent' (that title) or 'user' (renamed by hand). Only 'prompt' titles are ever replaced.
ALTER TABLE threads ADD COLUMN title_source TEXT NOT NULL DEFAULT 'prompt';
-- Chats created before this version keep their title (some were renamed by hand, and none is at its first turn).
UPDATE threads SET title_source = 'user';
