-- 009 (Graphity T1.09): relationship resolution state.
--
-- `reference` records every explicit mention found in a document section and
-- how it resolved: resolved (unique target), ambiguous (several candidates, none
-- chosen) or unresolved (no candidate / only low-confidence candidates). It is a
-- derived table, rebuilt by the resolver; it never holds declarations.
-- `resolver_state` remembers the graph generation and scope the last run saw so
-- an unchanged graph is not re-resolved while any change (including a newly
-- added target for a previously unresolved mention) triggers re-resolution.
CREATE TABLE reference (
    from_id TEXT NOT NULL,
    mention TEXT NOT NULL,
    kind TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('resolved','ambiguous','unresolved')),
    method TEXT NOT NULL,
    target_id TEXT,
    candidates_json TEXT NOT NULL,
    PRIMARY KEY (from_id, mention, kind)
) WITHOUT ROWID;
CREATE INDEX idx_reference_state ON reference(state);
CREATE INDEX idx_reference_target ON reference(target_id);

CREATE TABLE resolver_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL,
    scope TEXT NOT NULL
);
