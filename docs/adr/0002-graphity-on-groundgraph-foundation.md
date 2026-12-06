# ADR-0002: Graphity builds on the GroundGraph foundation

- Status: Accepted (conditional; the upstream audit is pending owner review)
- Date: 2026-12-04
- Related: owner decisions ADR-010 (rename to `graphity-*`), ADR-011 (runtime
  data under `~/.graphity/`) and ADR-013 (T1.01 audit, GO conditional) in the
  Graphity specification decision log.

## 1. Context

Graphity needs a Rust graph core, SQLite storage, tree-sitter extraction, search
and an MCP server. GroundGraph (MIT OR Apache-2.0) provides these for a single
repository, but assumes one repository root, writes `.groundgraph/` inside the
repository and has no workspace, multi-source or source-scoped ownership model.

## 2. Alternatives

1. Build the engine from scratch. Rejected: duplicates working extraction,
   storage and MCP code.
2. Depend on GroundGraph as an unmodified library. Rejected: the
   repository-root and identity assumptions conflict with workspace isolation.
3. Derive from a pinned GroundGraph revision, keep upstream notices, and extend
   it. Chosen.

## 3. Decision

- Derive Graphity from the pinned upstream revision recorded in the T1.01 audit.
  Keep SQLite + FTS5 as the only graph store.
- Add the workspace/project/source registry under `$GRAPHITY_HOME`, source
  namespaced identities and source-scoped contribution ownership.
- Keep `LICENSE-MIT`, `LICENSE-APACHE` and upstream copyright notices; Graphity
  is licensed MIT OR Apache-2.0, as GroundGraph is.
- Track upstream through a fetch-only `upstream` remote and bring changes in by
  merge or selective cherry-pick on the single trunk.
- Rename crates and binaries to `graphity-*` as a scheduled task; until then
  the upstream names remain.

## 4. Consequences

- Legacy repository-mode commands keep writing `.groundgraph/` until migrated;
  workspace-mode commands write only under `$GRAPHITY_HOME`.
- Documentation and the skill use the Graphity name but show the commands that
  exist today.
- Upstream security fixes can be merged, at the cost of resolving conflicts in
  renamed files.

## 5. Test implications

- Workspace isolation canaries, cross-source identity collision tests and
  incremental-equals-clean-rebuild tests guard the divergences from upstream.
- Contract tests keep the shipped skill consistent with the MCP tool list.
