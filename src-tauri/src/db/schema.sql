-- Durable user state. The search index can be rebuilt independently.
CREATE TABLE sessions (
    slot INTEGER PRIMARY KEY CHECK(slot >= 0),
    layout TEXT NOT NULL CHECK(json_valid(layout))
);
CREATE TABLE favorites (
    id INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    uri_json TEXT NOT NULL UNIQUE CHECK(json_valid(uri_json)),
    icon TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE workspaces (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    layout TEXT NOT NULL CHECK(json_valid(layout))
);
CREATE TABLE undo_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    op_type TEXT NOT NULL,
    payload_json TEXT NOT NULL CHECK(json_valid(payload_json)),
    created_ms INTEGER NOT NULL
);
