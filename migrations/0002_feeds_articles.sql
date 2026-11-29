CREATE TABLE feeds (
    id              INTEGER PRIMARY KEY,
    url             TEXT NOT NULL UNIQUE,
    title           TEXT NOT NULL,
    site_url        TEXT,
    icon_url        TEXT,
    created_at      TEXT NOT NULL,
    last_fetched_at TEXT
);

CREATE TABLE articles (
    id            INTEGER PRIMARY KEY,
    feed_id       INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
    -- Recognises the same Article across fetches; unique within its Feed.
    identity_key  TEXT NOT NULL,
    link          TEXT,
    title         TEXT NOT NULL,
    author        TEXT,
    published_at  TEXT,
    updated_at    TEXT,
    -- Sanitised HTML as delivered by the Feed.
    feed_content  TEXT NOT NULL,
    first_seen_at TEXT NOT NULL,
    -- Ordering key: publish time, else first-seen time.
    sort_at       TEXT NOT NULL,
    read_at       TEXT,
    UNIQUE (feed_id, identity_key)
);

CREATE INDEX articles_unread ON articles (sort_at DESC) WHERE read_at IS NULL;
CREATE INDEX articles_by_feed ON articles (feed_id, sort_at DESC);
