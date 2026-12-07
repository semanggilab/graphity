-- 012 (Graphity T2.04): content-addressed historical snapshots.
--
-- A snapshot is an immutable manifest (path -> content hash -> blob hash) of one
-- source at one point in time. Blobs hold the per-file graph contribution
-- (canonical JSON) addressed by the SHA-256 of their bytes, so unchanged files
-- are stored once across snapshots. Additive and forward-only; the live graph
-- never reads these tables. Rollback: restore a verified pre-upgrade backup.
CREATE TABLE snapshot (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    source_id TEXT NOT NULL,
    label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 128),
    revision TEXT,
    generation INTEGER NOT NULL,
    file_count INTEGER NOT NULL,
    stale_files INTEGER NOT NULL DEFAULT 0,
    manifest_hash TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0,1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
    UNIQUE (source_id, label)
);
CREATE TABLE snapshot_blob (
    blob_hash TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK (json_valid(payload))
);
CREATE TABLE snapshot_entry (
    snapshot_id TEXT NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    blob_hash TEXT NOT NULL REFERENCES snapshot_blob(blob_hash),
    PRIMARY KEY (snapshot_id, relative_path)
) WITHOUT ROWID;
CREATE INDEX idx_snapshot_entry_blob ON snapshot_entry(blob_hash);
