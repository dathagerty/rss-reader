-- The Feed's own description, and its format as shown to the owner
-- ('RSS', 'Atom', 'JSON Feed', 'standard.site').
ALTER TABLE feeds ADD COLUMN description TEXT;
ALTER TABLE feeds ADD COLUMN format TEXT;
