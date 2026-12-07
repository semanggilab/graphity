-- Record the Git identity observed across a successful source ingest. Missing
-- rows mean unknown, never current. Rollback: restore a verified pre-upgrade
-- backup; the migration transaction rolls back on failure. Older binaries must
-- reject schema version 11.
CREATE TABLE source_revision (
    source_id TEXT PRIMARY KEY,
    identity_json TEXT NOT NULL CHECK(json_valid(identity_json))
) WITHOUT ROWID;
