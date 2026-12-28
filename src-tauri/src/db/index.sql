-- Rebuildable metadata only. This migration does not start an index scan.
CREATE TABLE roots (
    id INTEGER PRIMARY KEY,
    uri_json TEXT NOT NULL UNIQUE CHECK(json_valid(uri_json)),
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    last_scan INTEGER
);
CREATE TABLE entries (
    id INTEGER PRIMARY KEY,
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    parent_path TEXT NOT NULL,
    path TEXT NOT NULL,
    name TEXT NOT NULL,
    is_dir INTEGER NOT NULL,
    size INTEGER,
    modified_ms INTEGER,
    ext TEXT,
    UNIQUE(root_id, path)
);
CREATE INDEX entries_parent ON entries(root_id, parent_path);
CREATE INDEX entries_name ON entries(name COLLATE NOCASE);
CREATE VIRTUAL TABLE entries_fts USING fts5(
    name, path, content='entries', content_rowid='id', tokenize='unicode61'
);
CREATE TRIGGER entries_insert AFTER INSERT ON entries BEGIN
    INSERT INTO entries_fts(rowid,name,path) VALUES(new.id,new.name,new.path);
END;
CREATE TRIGGER entries_delete AFTER DELETE ON entries BEGIN
    INSERT INTO entries_fts(entries_fts,rowid,name,path) VALUES('delete',old.id,old.name,old.path);
END;
CREATE TRIGGER entries_update AFTER UPDATE OF name,path ON entries BEGIN
    INSERT INTO entries_fts(entries_fts,rowid,name,path) VALUES('delete',old.id,old.name,old.path);
    INSERT INTO entries_fts(rowid,name,path) VALUES(new.id,new.name,new.path);
END;
CREATE TABLE dir_stats (
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    total_size INTEGER NOT NULL,
    file_count INTEGER NOT NULL,
    dir_count INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    PRIMARY KEY(root_id, path)
);
