-- How much memory renders may use on this computer, and when one last ran out of it. A missing
-- level means the one recommended for the computer's memory.
CREATE TABLE render_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    memory TEXT CHECK (memory IN ('light', 'balanced', 'fast')),
    out_of_memory_at INTEGER
);

PRAGMA user_version = 77;
