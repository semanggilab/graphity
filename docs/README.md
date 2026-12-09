Graphity documentation. Entry point for the Markdown documents in this folder. Paths are relative to `docs/`. Documents marked **(zh)** are written in Chinese and come from the upstream foundation; some still use the upstream name "GroundGraph" and describe pre-Graphity behavior.

The product specification (requirements, architecture, task ledger) is owner-controlled and is **not** in this repository. This folder holds code-level documentation only. The top-level [README](../README.md) remains the best starting point for installing and using Graphity.

# Usage

## Getting started

| Document | What it covers |
|---|---|
| [graphity-overview.md](graphity-overview.md) | What Graphity is and how the pieces fit together |
| [graphity-workspace.md](graphity-workspace.md) | Workspace, project and source onboarding |
| [graphity-ingest.md](graphity-ingest.md) | Ingest internals: incremental delta planning, parallel extraction, chunked commits, concurrency knobs and failure semantics |
| [environment.md](environment.md) | Environment variables |
| [cli-exit-codes.md](cli-exit-codes.md) **(zh)** | CLI exit code contract |

## Agents and MCP

| Document | What it covers |
|---|---|
| [agent-mcp.md](agent-mcp.md) | Using Graphity from agents and MCP clients: config, tool selection, policy |
| [graphity-mcp.md](graphity-mcp.md) | Workspace-scoped MCP tools |

## Documents and media

| Document | What it covers |
|---|---|
| [graphity-office-media.md](graphity-office-media.md) | PDF, Office and media extraction |

## Revisions and history

| Document | What it covers |
|---|---|
| [graphity-revision-views.md](graphity-revision-views.md) | Branch and worktree revision views |
| [graphity-history.md](graphity-history.md) | Historical graph and snapshots |

## Engineering intelligence and integration

| Document | What it covers |
|---|---|
| [graphity-intelligence.md](graphity-intelligence.md) | Engineering intelligence |
| [graphity-integration.md](graphity-integration.md) | Lean Engineering / Semanggi integration |

## Code intelligence and migration

| Document | What it covers |
|---|---|
| [java-semantics.md](java-semantics.md) **(zh)** | Java structure layer, JDK bindings, Spring Data JPA candidates |
| [java-dispatch.md](java-dispatch.md) **(zh)** | Java string-ID dispatch candidates |
| [effects.md](effects.md) **(zh)** | Business action effects and writer lookup |
| [migration-workflow.md](migration-workflow.md) **(zh)** | Source migration work packages and evidence |

# Development

## Architecture decisions

| Document | What it covers |
|---|---|
| [adr/0001-scip-and-stack-graphs.md](adr/0001-scip-and-stack-graphs.md) **(zh)** | SCIP interoperability and cross-file symbol resolution |
| [adr/0002-graphity-on-groundgraph-foundation.md](adr/0002-graphity-on-groundgraph-foundation.md) | Graphity builds on the GroundGraph foundation |
| [adr/0003-revision-views.md](adr/0003-revision-views.md) | Branch/worktree revision views are isolated sources |
| [adr/0004-historical-snapshots.md](adr/0004-historical-snapshots.md) | Content-addressed historical snapshots |

## Release

| Document | What it covers |
|---|---|
| [publishing.md](publishing.md) | Release and crates.io checks |

## Upstream and background material

Kept for reference; not normative for Graphity.

| Document | What it covers |
|---|---|
| [dev-architecture-zh.md](dev-architecture-zh.md) **(zh)** | Upstream developer documentation |
| [whitepaper-zh.md](whitepaper-zh.md) **(zh)** ([PDF](whitepaper-zh.pdf)) | Upstream white paper |
| [implementation-plan.md](implementation-plan.md) **(zh)** | Upstream implementation and acceptance plan |
| [codegraph-benchmark-and-roadmap.md](codegraph-benchmark-and-roadmap.md) **(zh)** | Upstream CodeGraph comparison and roadmap |
| [design-review-2026-09-26.md](design-review-2026-09-26.md) **(zh)** | Upstream design review |
| [visualization-design.md](visualization-design.md) | Web visualization design (upstream) |
| [plans/](plans/) **(zh)** | Dated upstream plans |
| [superpowers/specs/](superpowers/specs/) | Upstream design specs |

Diagrams used by the README are in [images/](images/).
