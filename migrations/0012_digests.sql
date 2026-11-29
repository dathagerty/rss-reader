-- A Digest is a frozen snapshot of the Articles it was created with.
CREATE TABLE digests (
    id         INTEGER PRIMARY KEY,
    -- 'unread', 'starred', 'folder', or 'feed'
    scope      TEXT NOT NULL,
    scope_id   INTEGER,
    -- Human label of the scope when created ("All unread", a Folder name...).
    label      TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE digest_articles (
    digest_id  INTEGER NOT NULL REFERENCES digests(id) ON DELETE CASCADE,
    article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    PRIMARY KEY (digest_id, article_id)
);
CREATE INDEX digest_articles_by_article ON digest_articles (article_id);
