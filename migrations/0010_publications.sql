-- 'syndication' (RSS/Atom/JSON Feed) or 'standard_site' (an AT Protocol
-- Publication; feeds.url then holds its at:// URI).
ALTER TABLE feeds ADD COLUMN kind TEXT NOT NULL DEFAULT 'syndication';
ALTER TABLE feeds ADD COLUMN publication_did TEXT;
ALTER TABLE feeds ADD COLUMN publication_pds TEXT;
-- The Publication's base URL; Document links are this plus their path.
ALTER TABLE feeds ADD COLUMN publication_url TEXT;
