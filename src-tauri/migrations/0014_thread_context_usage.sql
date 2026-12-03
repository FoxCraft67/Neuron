-- Latest context window usage per thread (tokens in the last request, model's window size, and last compaction time).
ALTER TABLE threads ADD COLUMN context_tokens INTEGER;
ALTER TABLE threads ADD COLUMN context_window INTEGER;
ALTER TABLE threads ADD COLUMN context_compacted_at INTEGER;
