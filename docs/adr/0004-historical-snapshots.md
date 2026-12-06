# ADR-0004: Content-addressed historical snapshots

- Status: Proposed (implements T2.04; retention defaults pending owner review)
- Date: 2026-12-06

## Context

R16 needs historical queries, snapshot comparison, retention and GC without
"premature full historical database duplication" (spec decision log).

## Alternatives

1. Copy the SQLite file per snapshot. Rejected: duplicates everything.
2. Revision column on every row. Rejected: ADR-0003 reasoning; slows live queries.
3. Immutable manifest of per-file graph contributions in content-addressed blobs
   inside the workspace DB. Chosen.

## Decision

Schema v12 adds `snapshot`, `snapshot_entry`, `snapshot_blob`. A blob is the
canonical JSON of one file's contribution (nodes, edges, evidence, claims, FTS
rows, contribution and manifest rows) keyed by the SHA-256 of its bytes, so
unchanged files are stored once. Labels are immutable per source. Capture runs in
one transaction under the workspace writer lock. Stale files (`dirty_journal`)
are counted and the snapshot reports `partial`.

Historical queries and restore materialize a snapshot into a separate throw-away
store; the live graph is never read or written. Blobs are hash-verified before
use and columns are validated against the schema. Diff loads only blobs whose
content hash differs. Retention: pinned snapshots and the newest N unpinned per
source are kept (default 5, explicit `--yes` required); GC removes only blobs no
remaining snapshot references.

## Consequences

- Snapshots grow the workspace DB (and backups); GC is manual, never automatic.
- A snapshot restores the graph state, not source files; freshness against the
  current files is not claimed (warning on every historical result).
- Rollback: restore a pre-upgrade backup; older binaries reject schema v12.
