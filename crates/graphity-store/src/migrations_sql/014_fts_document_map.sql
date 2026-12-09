-- Bug 2026-12-10: apply-time FTS replacement ran `DELETE FROM node_fts WHERE
-- node_id=?`, but `node_id` is an FTS5 UNINDEXED column — every delete was a
-- full scan of the entire FTS index (fts5NextMethod dominating CPU for hours
-- when a workspace re-applies thousands of files). `fts_document` maps
-- node_id to the exact FTS rowid so apply/GC delete one row (O(log n))
-- instead of scanning, and inserts reuse the freed rowid.
--
-- IF NOT EXISTS / DO NOTHING keep the migration safe on databases where the
-- table already exists without a recorded version (e.g. a downgrade that only
-- rewinds schema_version): the backfill then finds every row already mapped.
CREATE TABLE IF NOT EXISTS fts_document (
    node_id TEXT PRIMARY KEY,
    fts_rowid INTEGER NOT NULL UNIQUE
) WITHOUT ROWID;

-- Backfill the mapping from existing FTS rows once (node_fts always exists by
-- version 3). MIN(rowid) also dedupes any historical double-inserts: one
-- node_id must map to exactly one FTS row, and the extras are removed below.
INSERT INTO fts_document (node_id, fts_rowid)
    SELECT node_id, MIN(rowid) FROM node_fts
    WHERE true
    GROUP BY node_id
    ON CONFLICT DO NOTHING;

DELETE FROM node_fts WHERE rowid NOT IN (SELECT fts_rowid FROM fts_document);
