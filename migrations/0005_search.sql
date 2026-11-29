-- Full-text index of Articles, keyed by article id. The core writes plain
-- text (markup stripped) here whenever an Article's content changes.
CREATE VIRTUAL TABLE articles_fts USING fts5(
    title,
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER articles_fts_delete AFTER DELETE ON articles BEGIN
    DELETE FROM articles_fts WHERE rowid = old.id;
END;
