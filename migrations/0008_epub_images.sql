-- Whether this Feed's EPUBs include (device-prepared) images.
ALTER TABLE feeds ADD COLUMN epub_images INTEGER NOT NULL DEFAULT 1;
