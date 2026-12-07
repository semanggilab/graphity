-- 008 (Graphity T1.04/T1.06 gap closure).
-- manifest gains the stat fingerprint used to skip re-hashing unchanged files
-- (size, mtime, and the time the row was scanned for the racy-timestamp guard).
-- semantic_cache persists validated semantic-adapter results; keys already
-- include workspace/provider/model/prompt/schema/policy (see engine adapter).
ALTER TABLE manifest ADD COLUMN size INTEGER;
ALTER TABLE manifest ADD COLUMN mtime_ns INTEGER;
ALTER TABLE manifest ADD COLUMN scanned_at_ns INTEGER;

CREATE TABLE semantic_cache (
    cache_key TEXT PRIMARY KEY,
    payload TEXT NOT NULL,
    created_generation INTEGER NOT NULL
) WITHOUT ROWID;
