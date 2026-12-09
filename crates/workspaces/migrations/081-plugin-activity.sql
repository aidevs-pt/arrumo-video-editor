-- What plugin code did on this computer: one entry each time the app ran it. An entry holds no
-- content, only who, what kind, how it ended and how much. It refers to no other table, so it
-- stays readable after its plugin or its workspace is gone; workspace ids are never used twice.
-- The kinds and outcomes are checked by the app, so a later kind needs no new table.
CREATE TABLE plugin_activity (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    plugin_id TEXT NOT NULL,
    package_sha256 TEXT NOT NULL CHECK (length(package_sha256) = 64),
    workspace_id INTEGER,
    kind TEXT NOT NULL,
    subject TEXT,
    outcome TEXT NOT NULL,
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    bytes_in INTEGER NOT NULL CHECK (bytes_in >= 0),
    bytes_out INTEGER CHECK (bytes_out >= 0),
    at INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE INDEX plugin_activity_by_plugin ON plugin_activity(plugin_id, id);

PRAGMA user_version = 81;
