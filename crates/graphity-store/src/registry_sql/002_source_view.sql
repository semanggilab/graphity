-- T2.03: a revision view is a source that is a branch/worktree/checkout of a
-- base source. It is indexed independently under its own immutable source_id
-- (so identities cannot collide) and is excluded from default queries.
CREATE TABLE source_view (
    source_id TEXT PRIMARY KEY REFERENCES source(source_id) ON DELETE CASCADE,
    base_source_id TEXT NOT NULL REFERENCES source(source_id),
    label TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('git-worktree','checkout')),
    CHECK (source_id <> base_source_id)
);
CREATE INDEX idx_source_view_base ON source_view(base_source_id);
-- A view cannot be the base of another view, and a base cannot become a view.
CREATE TRIGGER source_view_base_is_not_view_ins BEFORE INSERT ON source_view
WHEN EXISTS (SELECT 1 FROM source_view WHERE source_id = NEW.base_source_id)
  OR EXISTS (SELECT 1 FROM source_view WHERE base_source_id = NEW.source_id)
BEGIN SELECT RAISE(ABORT, 'view of a view is not allowed'); END;
