ALTER TABLE roots ADD COLUMN ignore_globs TEXT NOT NULL DEFAULT '[]';
ALTER TABLE roots ADD COLUMN content INTEGER NOT NULL DEFAULT 0;
CREATE VIRTUAL TABLE documents USING fts5(body,tokenize='unicode61');
CREATE TRIGGER documents_delete AFTER DELETE ON entries BEGIN
    DELETE FROM documents WHERE rowid=old.id;
END;
