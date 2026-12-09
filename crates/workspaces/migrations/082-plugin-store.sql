-- A plugin's own key-value data: one store for each workspace, and one for calls made for the
-- whole app (no workspace). It goes with the workspace, and with the plugin when it is removed.
CREATE TABLE plugin_store (
    plugin_id TEXT NOT NULL,
    workspace_id INTEGER REFERENCES workspaces(id) ON DELETE CASCADE,
    key TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 128),
    value BLOB NOT NULL
) STRICT;

-- Workspace ids start at 1, so 0 stands for the whole app.
CREATE UNIQUE INDEX plugin_store_entry ON plugin_store(plugin_id, ifnull(workspace_id, 0), key);

PRAGMA user_version = 82;
