-- Latest EPUB download of each Article, for the OPDS "Mark read" list.
CREATE TABLE downloads (
    article_id    INTEGER PRIMARY KEY REFERENCES articles(id) ON DELETE CASCADE,
    downloaded_at TEXT NOT NULL
);
CREATE INDEX downloads_recent ON downloads (downloaded_at DESC);
