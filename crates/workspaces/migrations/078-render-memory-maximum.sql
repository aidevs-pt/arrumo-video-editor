-- Adds the Maximum level, which renders several parts of a video at once.
CREATE TABLE render_settings_new (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    memory TEXT CHECK (memory IN ('light', 'balanced', 'fast', 'maximum')),
    out_of_memory_at INTEGER
);

INSERT INTO render_settings_new (id, memory, out_of_memory_at)
SELECT id, memory, out_of_memory_at FROM render_settings;

DROP TABLE render_settings;

ALTER TABLE render_settings_new RENAME TO render_settings;

PRAGMA user_version = 78;
