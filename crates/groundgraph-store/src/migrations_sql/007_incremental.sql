-- 007 (Graphity T1.04): file-level incremental indexing state.
--
-- `manifest` is the per-(source, file) record of what was indexed: content hash
-- and the extractor fingerprint it was produced with. `dependency` records which
-- files' extraction depended on other files (invalidation). `dirty_journal`
-- keeps files whose last extraction failed so they stay visibly stale and are
-- retried. `graph_state.generation` is bumped once per committed change set.
CREATE TABLE manifest (
    source_id TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    extractor_fingerprint TEXT NOT NULL,
    generation INTEGER NOT NULL,
    PRIMARY KEY (source_id, relative_path)
) WITHOUT ROWID;

CREATE TABLE dependency (
    source_id TEXT NOT NULL,
    dependent_path TEXT NOT NULL,
    input_path TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (source_id, dependent_path, input_path)
) WITHOUT ROWID;
CREATE INDEX idx_dependency_input ON dependency(source_id, input_path);

CREATE TABLE dirty_journal (
    source_id TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY (source_id, relative_path)
) WITHOUT ROWID;

CREATE TABLE graph_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL
);
INSERT INTO graph_state (id, generation) VALUES (1, 0);
