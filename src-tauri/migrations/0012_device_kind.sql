-- Remember whether a paired client is a desktop or a phone (default access level and UI icon).
ALTER TABLE remote_clients ADD COLUMN kind TEXT NOT NULL DEFAULT 'desktop';
