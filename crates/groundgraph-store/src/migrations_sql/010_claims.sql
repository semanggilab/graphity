-- Additive T1.10 claim/evidence associations. Existing edges and evidence stay
-- authoritative; claim support is removed when either referenced row is gone.
-- Rollback: restore a verified pre-upgrade SQLite backup. An older binary must
-- reject schema version 10; dropping these tables would discard reviews and is
-- not an automatic downgrade path. The migration transaction rolls back on error.
CREATE TABLE graph_claim (
    id TEXT PRIMARY KEY,
    subject_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    edge_id TEXT REFERENCES edge_assertions(id) ON DELETE CASCADE,
    predicate TEXT NOT NULL CHECK(length(predicate) > 0),
    value_json TEXT NOT NULL CHECK(json_valid(value_json)),
    scope TEXT NOT NULL CHECK(length(scope) > 0),
    unit TEXT,
    revision TEXT,
    method TEXT NOT NULL CHECK(method IN ('deterministic','explicit','inferred'))
);
CREATE INDEX idx_graph_claim_comparison ON graph_claim(subject_id, predicate, scope, unit, revision);
CREATE INDEX idx_graph_claim_edge ON graph_claim(edge_id);
CREATE TABLE claim_evidence (
    claim_id TEXT NOT NULL REFERENCES graph_claim(id) ON DELETE CASCADE,
    evidence_id TEXT NOT NULL REFERENCES evidence(id) ON DELETE CASCADE,
    PRIMARY KEY(claim_id, evidence_id)
) WITHOUT ROWID;
CREATE INDEX idx_claim_evidence_evidence ON claim_evidence(evidence_id);
-- Review history is deliberately independent of derived rows: deleting or
-- rebuilding source contributions must not erase a human declaration.
CREATE TABLE claim_review (
    id INTEGER PRIMARY KEY,
    subject_id TEXT NOT NULL,
    edge_id TEXT,
    predicate TEXT NOT NULL,
    value_json TEXT NOT NULL,
    scope TEXT NOT NULL,
    unit TEXT,
    revision TEXT,
    method TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('confirmed','rejected')),
    reviewer TEXT NOT NULL CHECK(length(reviewer) > 0),
    reviewed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
CREATE INDEX idx_claim_review_identity ON claim_review(subject_id, predicate, scope, id);
