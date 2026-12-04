ALTER TABLE articles ADD COLUMN starred_at TEXT;
CREATE INDEX articles_starred ON articles (sort_at DESC) WHERE starred_at IS NOT NULL;

-- Set when the owner unsubscribes but Starred Articles remain; such Feeds
-- are not listed or polled, and exist only so those Articles keep a source.
ALTER TABLE feeds ADD COLUMN unsubscribed_at TEXT;
