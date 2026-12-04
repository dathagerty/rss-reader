ALTER TABLE feeds ADD COLUMN extract_content INTEGER NOT NULL DEFAULT 0;

-- Sanitised HTML recovered from the Article's page.
ALTER TABLE articles ADD COLUMN extracted_content TEXT;
-- NULL: not wanted; 'pending'; 'done'; 'failed'.
ALTER TABLE articles ADD COLUMN extraction_status TEXT;
ALTER TABLE articles ADD COLUMN extraction_error TEXT;
