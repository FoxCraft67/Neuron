-- Participant that wrote the task: it is told when the work it handed out is done.
ALTER TABLE group_tasks ADD COLUMN given_by TEXT;
