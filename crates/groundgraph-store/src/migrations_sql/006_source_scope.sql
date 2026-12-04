-- 006 (Graphity T1.03): source-scoped identity and contribution ownership.
--
-- Additive and forward-only: legacy rows keep `source_id` NULL. Source-scoped
-- ids are namespaced by the immutable source id (`<source_id>::<local id>`) at
-- the write boundary, so the same relative path in two sources never collides.
-- `contribution` records which (source, file) produced each node/edge/evidence
-- row; a row is garbage-collected only when its last contribution is removed,
-- so shared evidence survives the deletion of one owner.
ALTER TABLE nodes ADD COLUMN source_id TEXT;
ALTER TABLE edge_assertions ADD COLUMN source_id TEXT;
ALTER TABLE evidence ADD COLUMN source_id TEXT;

CREATE TABLE contribution (
    source_id TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('node','edge','evidence')),
    target_id TEXT NOT NULL,
    PRIMARY KEY (source_id, relative_path, target_kind, target_id)
) WITHOUT ROWID;

CREATE INDEX idx_contribution_target ON contribution(target_kind, target_id);
CREATE INDEX idx_nodes_source ON nodes(source_id);
CREATE INDEX idx_edges_source ON edge_assertions(source_id);
CREATE INDEX idx_evidence_source ON evidence(source_id);
