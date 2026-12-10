# Revision Views and History

For indexed Git repositories, revision views and historical snapshots have
their own isolation and retention rules.

- Branch/worktree revision views: `docs/graphity-revision-views.md`
  (`source add-view`, `views`, `switch-view`, `remove-view`; registry schema
  v2, ADR-0003).
- Content-addressed snapshots, historical query, diff, retention and GC:
  `docs/graphity-history.md` (graph schema v12, ADR-0004).
- Snapshot diffing: `graph-diff` (`graph-export.md`).

Follow those documents for their commands and scope. Keep per-view isolation
intact: do not mix views in one query flow, and label unresolved, truncated
or stale snapshots as such.
