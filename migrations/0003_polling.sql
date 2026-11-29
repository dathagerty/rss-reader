-- Polling schedule and conditional-GET state per Feed.
ALTER TABLE feeds ADD COLUMN poll_interval_minutes INTEGER; -- NULL: use the configured default
ALTER TABLE feeds ADD COLUMN etag TEXT;
ALTER TABLE feeds ADD COLUMN last_modified TEXT;
ALTER TABLE feeds ADD COLUMN next_poll_at TEXT;
ALTER TABLE feeds ADD COLUMN consecutive_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE feeds ADD COLUMN last_error TEXT;

CREATE INDEX feeds_due ON feeds (next_poll_at);
