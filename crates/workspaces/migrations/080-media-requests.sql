-- The media limits become "ask me above" amounts. Without a mode Arrumo asks; 'make_all' makes
-- what the agent orders without asking; 'none' orders nothing, which a stored 0 pieces meant.
ALTER TABLE media_order_limits ADD COLUMN mode TEXT CHECK (mode IN ('make_all', 'none'));

UPDATE media_order_limits SET mode = 'none', max_media = NULL, max_clips = NULL WHERE max_media = 0;

-- What a plan or a revision ordered above the usual amount, waiting for the creator's answer.
CREATE TABLE media_requests (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id INTEGER NOT NULL,
    run_id INTEGER NOT NULL REFERENCES generation_runs(id) ON DELETE CASCADE,
    stage TEXT NOT NULL CHECK (stage IN ('assets', 'preview')),
    pieces INTEGER NOT NULL CHECK (pieces >= 0),
    clips INTEGER NOT NULL CHECK (clips >= 0),
    usual_pieces INTEGER NOT NULL CHECK (usual_pieces >= 0),
    usual_clips INTEGER NOT NULL CHECK (usual_clips >= 0),
    kinds_json TEXT NOT NULL CHECK (json_valid(kinds_json)),
    answer TEXT CHECK (answer IN ('all', 'usual')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE INDEX media_requests_by_run ON media_requests(run_id);

PRAGMA user_version = 80;
