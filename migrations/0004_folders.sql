CREATE TABLE folders (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    created_at TEXT NOT NULL
);

-- Each Feed is in at most one Folder; deleting the Folder unfiles it.
ALTER TABLE feeds ADD COLUMN folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL;
-- The owner's name for the Feed, shown instead of the feed's own title.
ALTER TABLE feeds ADD COLUMN title_override TEXT;
