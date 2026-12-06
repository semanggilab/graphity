# ADR-0003: Branch/worktree revision views are isolated sources

- Status: Proposed (implements T2.03; the specification leaves the exact
  representation open, so this needs owner review — `spec/08-decisions.md`
  "Determine exact branch/worktree representation and retention in T2")
- Date: 2026-12-06

## Context

T2.03 (R15) requires two worktrees with conflicting code to yield independent,
correct queries, with writer locking, a switch/delete lifecycle and source
identity. Identities are namespaced by the immutable `source_id`; one logical
graph database exists per workspace with a single writer.

## Alternatives

1. Revision as a column on every row (one shared identity per artifact). Rejected:
   conflicting copies would collide and every query needs a revision predicate.
2. One database per branch. Rejected: duplicates the store, breaks cross-source
   resolution inside a workspace, multiplies backup/migration cost.
3. A view is an ordinary source registered as a *view of a base source*. Chosen.

## Decision

- Registry migration 2 adds `source_view(source_id, base_source_id, label, kind)`.
  A view has its own immutable `source_id`, inherits project and kind, and a view
  of a view is rejected (trigger + API check).
- `kind` is `git-worktree` only when the root's `.git` file points into
  `<base>/.git/worktrees/` **and** the admin dir links back to the root
  (read from files; Git is never executed). Anything else is `checkout`.
- Views are excluded from default query scope; they are queried by selecting the
  view as `source`. Reference resolution runs in two partitions: ordinary sources,
  and each view alone, so conflicting copies never link to each other.
- Switch = relabel + normal incremental ingest (adds/changes/deletes/renames are
  reconciled by the existing manifest). Remove = purge the view's contributions,
  then unregister; files are never touched. A base with views cannot be
  unregistered.
- All views share the workspace writer lock (ADR-008).

## Consequences

- Shared (project-less) documents are not resolved into views (documented limit).
- The view stores a full index of its checkout; overlay/deduplication of unchanged
  files is not implemented (storage grows per view). Revisit with T2.04 snapshots.
- Rollback: registry v2 only adds a table; an older binary rejects schema v2.

## Test implications

`t2_03a_*` (store, engine lock, CLI e2e incl. forged `.git` files, deletion
reconciliation, purge isolation).
