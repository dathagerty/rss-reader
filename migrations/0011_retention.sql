-- Articles deleted by retention, remembered so polling does not bring them
-- back while they are still in the upstream feed. A tombstone is dropped
-- once its item no longer appears in a fetch of the Feed.
CREATE TABLE article_tombstones (
    feed_id      INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
    identity_key TEXT NOT NULL,
    deleted_at   TEXT NOT NULL,
    PRIMARY KEY (feed_id, identity_key)
);

CREATE INDEX articles_read_at ON articles (read_at) WHERE read_at IS NOT NULL;
