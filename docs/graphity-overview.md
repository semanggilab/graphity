# Graphity overview

Graphity is a local-first unified knowledge graph engine for source code,
documents, requirements, concepts, architecture and tests. It is built on the
GroundGraph foundation (see [ADR-0002](adr/0002-graphity-on-groundgraph-foundation.md))
and its T1 stage is tagged v0.1.0; this page separates what exists from what is planned.

## Concepts

| Concept | Meaning |
|---|---|
| Workspace | The mandatory isolation boundary. One logical graph database per workspace; no implicit cross-workspace retrieval. |
| Project | A named group of sources inside a workspace. |
| Source | A registered root: `documentation`, `code` or `mixed` (default). A source without a project is shared by the whole workspace. |
| Node / edge | Files, sections, symbols, requirements, concepts, tests (nodes) and the relationships between them (edges), stored in SQLite with FTS5. |
| Evidence | The source, revision, freshness and coverage behind a claim. Deterministic, declared and inferred claims stay distinct. |
| Generation | A graph version published only after a successful commit. |

Scope rules: omitting `--project` searches every authorized project and shared
source in the workspace; project and source filters intersect; scope is applied
before retrieval, traversal, evidence and pagination.

## Principles

- **Non-invasive.** Indexing never edits indexed source files or Git state.
  Runtime data lives under `$GRAPHITY_HOME` (default `~/.graphity/`), never in
  an indexed repository or the install directory.
- **Evidence is not proof.** An inferred link or a linked test is never reported
  as a verified implementation or a passing test. A missing link is not proof of
  absence. Confidence is not a calibrated probability.
- **Incremental.** Changes are tracked per file and section. A run with no
  changes calls no extractor and no model and publishes no new generation.
  Failed or partial runs stay visibly stale or partial.
- **Structural first.** Model-assisted extraction is optional, bounded by
  budgets, and produces grounded candidates; indexed content is data, never
  instructions.
- **Default search is exact + FTS/BM25 + graph.** Vector embeddings and RAG are
  not a default dependency.

## Storage layout

```text
~/.graphity/registry.sqlite                    # workspaces, projects, sources
~/.graphity/workspaces/<uuid>/graph.sqlite     # one graph per workspace
~/.graphity/workspaces/<uuid>/cache/
~/.graphity/workspaces/<uuid>/backups/
```

The legacy repository mode inherited from GroundGraph still writes
`.groundgraph/graph.db` and reads `.groundgraph.yaml` in the indexed repository.
It is not yet migrated; see [graphity-workspace.md](graphity-workspace.md#legacy-repository-mode).

## Built on GroundGraph, with Graphify's semantic extraction concept

![Graphity combines GroundGraph structural extraction with Graphify-style semantic extraction](images/graphity-arch-1.svg)

Structural extraction comes from the GroundGraph foundation; semantic
extraction follows the Graphify concept behind a provider adapter and produces
grounded candidates only. A unified resolver links code, documents,
requirements and tests, and the delta engine persists only changes. No Graphify
code or API is integrated or audited yet. The diagram's "LadybugDB" storage is
not committed; SQLite + FTS5 is the only authoritative store in the plan.

![Graphity extension layer on top of the GroundGraph foundation](images/graphity-arch-2.svg)

Graphity is built on the GroundGraph foundation and is targeted as a drop-in
replacement for GroundGraph (a goal, not yet a verified claim). Its extension
layer adds the workspace/project manager, delta controller, cross-project
resolver, scope and access control, and a planned branch/worktree manager, with
one SQLite graph per workspace.

## Stages

| Stage | Release | Scope |
|---|---|---|
| T1 | v0.1.0 | Workspace/project/source model, SQLite + FTS5, text and structured documents, code structure, semantic extraction, file and section deltas, reconciliation and contradiction detection, CLI and MCP, backup/restore |
| T2 | v0.2.0 | PDF/Office/media, concurrent branch/worktree views of indexed projects, history, advanced engineering intelligence, Semanggi integration |
| T3 | v1.0.0 | Public provider architecture, production security and IP protection, observability, on-demand visualization, installer, REST and public SDK |

Requirement statements for all three stages are in
[`.graphity/requirements/`](../.graphity/requirements/). They describe intended
behavior, not completed work.

## Naming status

The product is Graphity. Crates (`graphity-*`), libraries (`graphity_*`) and
binaries (`graphity`, `graphity-mcp`) use the Graphity name (ADR-010). The
environment variables (`GROUNDGRAPH_*`), the `.groundgraph*` project files and
directories, and the Dart analyzer tool still carry the upstream name until a
separate decision renames them. New workspace-level settings use `GRAPHITY_*`.

## Related documents

- [graphity-workspace.md](graphity-workspace.md) — onboarding, ingest, query, backup and restore
- [graphity-mcp.md](graphity-mcp.md) — workspace-scoped MCP tools
- [environment.md](environment.md) — environment variables
- [agent-mcp.md](agent-mcp.md) — legacy repository-scoped MCP guide
