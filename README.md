<div align="center">

# GroundGraph

**A non-invasive *intent layer* for AI-assisted coding.**

GroundGraph builds an evidence-linked graph of your codebase — connecting requirements, docs, tests and code — so AI agents (and humans) get *grounded* context instead of guesses. It never touches your source: index caches live in the configured GroundGraph workspace, while human declarations and migration packages are retained separately.

[![CI](https://github.com/kyanosq/groundgraph/actions/workflows/ci.yml/badge.svg)](https://github.com/kyanosq/groundgraph/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust](https://img.shields.io/badge/rust-1.96-orange.svg)](rust-toolchain.toml)

**English** · [简体中文](README.zh-CN.md)

</div>

---

## What is GroundGraph?

The Graphity workspace ingest path also scans supported source files into
source-scoped structural symbols. Explicit references in indexed documents can
resolve to those symbols; duplicate matches remain ambiguous. Code extraction
uses tree-sitter and does not run the indexed code. This path does not yet
provide complete code-level call or import resolution. Files with declarations
that cannot be distinguished by their extracted signatures remain stale and
are reported as failed rather than assigning unstable identities.

Resolver and semantic ingest records can also carry source-owned claim evidence.
Removing a supporting file invalidates only its evidence; another source can
continue to support the same claim. Conflicting comparable values are
contradiction candidates, and an explicit review is not a passing test result.
The reconciliation API is internal; CLI and MCP query support is not yet
provided by this change.

Most "code intelligence" tools answer *"where is this symbol?"*. GroundGraph also answers *"what is this code **for**, and what proves it?"*

It indexes your repository into a SQLite graph of **nodes** (symbols, files, docs, requirements, tests, routes, DB tables…) and **edges** (calls, references, implements, verifies, persists…), where edges retain available **evidence and provenance**. On top of that graph it offers code search, impact analysis, dead-code detection, behavioral-fact extraction, and an AI **propose → human confirm** workflow for capturing business logic.

- **Non-invasive (zero write-back).** GroundGraph never edits, annotates, or commits to your code. Index caches use the configured workspace. Human declarations and migration work packages need separate versioned retention; they are not disposable caches.
- **Evidence and candidates stay distinct.** Heuristic calls are stored as candidate/proposed with provenance and confidence. Unresolved calls are not yet exhaustively inventoried; a missing edge does not prove absence.
- **AI proposes, humans confirm.** Business-logic candidates are generated from code/doc/test facts and only become authoritative after a human review step.
- **Tiered, multi-language.** A fast in-process tree-sitter backend covers breadth (Rust, TypeScript, Python, Go, Java, C, C++, Swift, C#, Ruby, PHP, Kotlin) plus a Dart analyzer sidecar; an *optional* SCIP/LSP overlay adds precise call/reference edges where you want them.

> GroundGraph is **not** a faster grep. It is the layer above retrieval: intent alignment, traceability, and doc/code drift. It self-hosts — GroundGraph indexes its own Rust source.

See the [offline evidence workspace](webui/README.md) and [design audit with remaining limits](docs/design-review-2026-09-26.md).

Java now includes a per-call-site inventory, optional JDK compiler bindings, and service-scoped Feign candidates. See [Java semantics](docs/java-semantics.md) for configuration and signature-ID migration.

Spring Data JPA inherited CRUD can project candidate table effects when the compiler proves a `JpaRepository` receiver and an exact source `@Entity` / explicit `@Table` mapping. Reads, deletes, and possible insert-or-update (`upsert`) are distinct; `save` is not proof of an INSERT or atomic SQL upsert. Shared `CrudRepository` names alone do not identify a JPA store. See the [scope and limits](docs/java-semantics.md#spring-data-jpa-crud-candidates).

## Highlights

- 🔎 **`search`** — hybrid retrieval: structural scoring (ids/names/paths/evidence/adjacency) **plus a BM25 fulltext content layer** over code bodies, doc comments and markdown bodies — bilingual (CJK bigrams), with a grounding source snippet per hit. Concept queries like `byte boundary panic` or `错位竞争` hit even when no identifier contains those words.
- 📋 **`check`** — doc→code drift detection: stale doc references (`doc_stale_code_ref` — a doc mentions a path/symbol that no longer exists), orphan requirements with **graph-suggested implementations** (`requirement_implementation_hint`), broken declared links, missing linked tests.
- 🧭 **`trace`** — endpoint → indexed downstream relationships, including candidates and explicit truncation (controller → service → impl → SQL → table).
- 💥 **`impact`** — which requirements, docs and tests a git diff affects.
- 🪦 **`dead-code`** — symbols unreachable from any entry point, with reasons and confidence (never auto-deletes).
- 🧪 **`facts` / `purity` / `constants` / `contract`** — static behavioral signals for refactoring & porting, with explicit semantic limits.
- 🧠 **`propose` / `candidate` / `logic`** — AI business-logic evidence packs and a human review workflow.
- 🔁 **`port-coverage` / `graph-equiv`** — compare source/target names and structure; these are not behavioral-equivalence checks.
- 📊 **`dashboard`** — a single self-contained offline HTML panel aggregating overview, business modules, feature clusters, checks, dead code, open questions and purity. No server, no CDN — open it from `file://`.
- 🔌 **MCP server** — expose the graph to AI agents via the Model Context Protocol. `get_subgraph` preserves assertion certainty, status, confidence, metadata and provenance; candidate links do not become facts at the protocol boundary.
- 🧩 **`install` / `watch`** — configure Cursor, Claude Code and Codex for MCP, then keep the graph refreshed during agent work.

Battle-tested on large codebases across languages: Redis (C, ~200k lines) indexes in ~11s, the TypeScript compiler repo (20k+ files) in ~28s (parallel parsing + a per-file parse budget that survives fixture corpora with intentional syntax errors), Django (Python), gin (Go) and gson (Java/Maven) validated end-to-end. SCIP enrichment is incremental — unchanged sources reuse the previous `.scip` instead of re-running the type-checker — and search ranking demotes tests/tools/examples so issue-style queries hit production code first (validated against real Redis issues).

## Install

### Precompiled binaries (recommended)

Download a build from [GitHub Releases](https://github.com/kyanosq/groundgraph/releases) — no Rust toolchain required. Every package includes both the `groundgraph` CLI and the `groundgraph-mcp` server.

**macOS / Linux** — extract anywhere and add its `bin/` to `PATH`:

```bash
curl -L https://github.com/kyanosq/groundgraph/releases/latest/download/groundgraph-<VERSION>-macos-universal.tar.gz | tar -xz
```

**Windows** (PowerShell):

```powershell
Invoke-WebRequest https://github.com/kyanosq/groundgraph/releases/latest/download/groundgraph-<VERSION>-windows-x86_64.zip -OutFile groundgraph.zip
Expand-Archive groundgraph.zip
```

Replace `<VERSION>` with the release version (e.g. `0.2.0`); on Linux pick `…-linux-x86_64.tar.gz` or `…-linux-aarch64.tar.gz`.

### Build from source

GroundGraph is a Rust workspace (a `rust-toolchain.toml` pins the exact toolchain):

```bash
git clone https://github.com/kyanosq/groundgraph.git
cd groundgraph

# Install the CLI (`groundgraph`) and the MCP server (`groundgraph-mcp`).
# `--locked` honours the committed Cargo.lock so the build is reproducible.
cargo install --locked --path crates/groundgraph-cli
cargo install --locked --path crates/groundgraph-mcp   # optional, for AI agents

# …or just build the binaries into target/release/
cargo build --release
```

## Quickstart

```bash
cd /path/to/your/repo

groundgraph init                    # create .groundgraph.yaml + .groundgraph/graph.db
groundgraph index                   # index docs + code into the graph
groundgraph install --agent cursor,claude # write local MCP config for agents
groundgraph watch                   # re-index when repository files change

groundgraph search "parse sql tables" # ranked, evidence-backed hits
groundgraph dead-code                 # unreachable symbols, with reasons
groundgraph trace UserController      # full downstream chain of an endpoint
groundgraph propose                   # AI business-logic evidence pack (+ prompt)
groundgraph dashboard                 # one-file offline HTML management panel
```

GroundGraph's graph cache stays under `.groundgraph/`. Delete that directory to start clean. `groundgraph install` may write agent configuration files such as `.cursor/mcp.json` or `.mcp.json`, but GroundGraph never annotates or rewrites your source files.

## Use as a Rust library

GroundGraph can also be embedded from Rust. Applications should depend on the
engine crate and import the curated `prelude`; lower-level modules are public
for advanced integrations, but `prelude` is the recommended external surface
during the `0.x` series.

```toml
[dependencies]
anyhow = "1"

# Git dependency before the first crates.io release:
groundgraph-engine = { git = "https://github.com/kyanosq/groundgraph", package = "groundgraph-engine" }

# After crates.io publication:
# groundgraph-engine = "0.2"
```

```rust
use groundgraph_engine::prelude::*;

fn main() -> anyhow::Result<()> {
    let repo_root = std::env::current_dir()?;

    init_repository(InitOptions::new(&repo_root))?;
    index_repository(IndexOptions::all(&repo_root))?;

    let result = run_search(SearchOptions::keywords(&repo_root, "auth session"))?;
    for hit in result.matches.iter().take(5) {
        println!("{} {}", hit.score, hit.id);
    }

    Ok(())
}
```

Crate layering:

- `groundgraph-core` — graph model, evidence and language batch types.
- `groundgraph-store` — SQLite-backed graph store.
- `groundgraph-engine` — high-level workflows for init, index, search, checks,
  impact, context packs and analysis reports.

## Graphity workspace onboarding (T1 preview)

Build and run the pinned Rust workspace (`cargo build --locked -p
groundgraph-cli`) or use an independently verified binary. Create the registry
outside your source directory; `$GRAPHITY_HOME` defaults to `~/.graphity` and
must be private to the current user. For example:

```sh
groundgraph workspace create my-workspace
groundgraph project add --workspace my-workspace my-project
groundgraph source add --workspace my-workspace --project my-project \
  --name docs --path /absolute/path/to/docs --kind documentation
groundgraph ingest --workspace my-workspace --source docs --mode structural
groundgraph query --workspace my-workspace --verify-freshness "search terms"
```

Omit `--project` when adding a source to make it shared within the workspace.
Supported source kinds are `documentation`, `code`, and `mixed` (default).
The query reports partial coverage when a bounded freshness check cannot fully
inspect the source. Model workers are optional and never called by this example.

## Graphity ingest (T1 preview)

`groundgraph ingest --workspace <ws> --source <source> [--json]` incrementally
indexes the text and structured documents (Markdown, text, HTML, JSON, YAML,
TOML, XML, SQL) of a source registered in the Graphity registry
(`$GRAPHITY_HOME` or `~/.graphity/registry.sqlite`; the graph lives under
`~/.graphity/`, never inside the indexed repository). A second run with no
changes extracts nothing and publishes no new generation. Symlinks are not
followed, oversized files are skipped, and a file that changes between scan and
extraction stays stale and is retried.

`--mode structural|semantic|adaptive|deep` (default `adaptive`) controls model
use: `structural` never calls a model; `adaptive` sends only prose-like sections;
`deep` runs two independent passes and keeps what both confirm. `--max-calls N`
is the per-run model budget: when it runs out the remaining sections are
reported as `deferred`, the file stays stale and the run exits non-zero
(`"partial": true` with `--json`); the next run does only the remaining work.
Transient worker failures are retried with exponential backoff (3 attempts).

Optional semantic extraction: `--semantic-worker /abs/path --worker-arg ...`
runs a local worker (prompt on stdin, JSON on stdout; empty environment, hard
timeout, output cap). Results are grounded `Concept` candidates, never facts.
Workers declared `--worker-external` are refused unless `--allow-external` is
given. The legacy GroundGraph code indexers (`index`, `schema-index`, ...) still
use `.groundgraph/` and are not yet migrated; Graphify has not been audited, so
only generic command workers are supported.

`groundgraph query --workspace <ws> [--project <project>] [--source <source>]
[--limit N] [--max-depth N] [--cursor <cursor>] [--verify-freshness] <query>` searches the registered
workspace and emits JSON. Project and source filters intersect; shared sources
are included with a project unless a source filter excludes them. Results and
traversal are bounded, evidence IDs are scope-filtered, and cursors are tied to
the query scope and graph generation. The same service is available through the
MCP `query_graph` tool when running `groundgraph-mcp --graphity`; that mode
excludes legacy repository-scoped tools. By default freshness is `unknown` (or
`stale` when a known change is detected), results are partial, and the CLI exits
4. Opt in with `--verify-freshness` or MCP `verify_freshness: true` to compare
source file hashes with the indexed manifest. The check reads at most 1,000
files, 16 MiB total, 2 MiB per file, and 10,000 directory entries across at
most eight sources; it does not extract or call a model. Unsupported files,
symlinks, errors, incomplete indexing, and exceeded limits leave coverage
unknown and results partial. Policy-excluded sensitive files and build/VCS
directories are not checked. A `current` result describes file content at the
time observed, not semantic completeness or proof of any claim or test.
For ordinary repositories with an in-root `.git` directory, ingest records the
observed Git revision and branch; query reports `stale` if they change. Git
metadata checks are bounded to eight sources per query; other layouts remain
unknown and the warning remains present.
Graphity MCP updates are disabled by default. To permit structural updates of
specific workspaces, start the server with `GRAPHITY_MCP_ALLOW_WRITE=1` and
`GRAPHITY_MCP_WRITE_WORKSPACES` set to a comma-separated list of workspace
UUIDs. An `update_graph` call may restrict project and source; without filters it
updates all enabled sources, up to 32 per call. It does not invoke a semantic
worker and reports per-source failures and partial coverage.

### Workspace backup and recovery

With writers stopped where practical, run `groundgraph backup --workspace <ws>
<new-bundle-directory>` to snapshot that workspace's registry metadata and graph,
including declarations and committed WAL data. The destination must not exist;
it is created with owner-only permissions. Backup takes SQLite writer locks and
fails if they cannot be acquired. It excludes source files and other workspaces.
Treat the bundle as sensitive: permissions do not encrypt it.

Run `groundgraph restore <bundle-directory> <new-home-directory>` to restore to
a separate, non-existing location. Restore validates checksums, SQLite integrity,
foreign keys, and the workspace identity before copying. Checksums detect
accidental changes; they do not authenticate a bundle from an untrusted source.
Set `GRAPHITY_HOME` to the restored directory, check indexed source paths and
freshness, and only then use it. Neither command overwrites an existing directory
or swaps the original workspace automatically. Each SQLite file in a bundle is
limited to 4 GiB. If a crash interrupts either command, inspect and remove only
the incomplete destination before retrying.

For a schema upgrade, first make a backup using a compatible binary, restore it
into a separate directory, and run `ingest` there with the newer binary. Verify
its query results and freshness before planning any manual replacement. The
current backup/restore code accepts complete graph schemas 7 through 11; it
rejects newer, incomplete, or older unsupported schemas. The migration test
covers 10 to 11 and leaves the original database unchanged. Keep the verified
backup until the upgrade is accepted.

## Command reference

Run `groundgraph --help` (or `groundgraph <command> --help`) for the full, authoritative list. The most-used commands:

| Area | Command | What it does |
| --- | --- | --- |
| **Setup** | `init`, `index`, `install`, `watch` | Create the workspace; index docs + code; configure agents; refresh the graph during edits |
| **Navigate** | `search`, `trace`, `graph`, `context`, `slice` | Find code, follow chains, render the graph, build context packs |
| **Overview** | `dashboard`, `features`, `stats` | Offline HTML management panel; functional-area clusters; command ledger |
| **Change impact** | `impact`, `graph-diff`, `select-tests` | What a diff affects; compare graph snapshots; which tests to run |
| **Quality** | `dead-code`, `similar`, `check`, `questions` | Unreachable code, duplicate clusters, consistency checks, open questions |
| **Behavioral facts** | `facts`, `purity`, `constants`, `contract` | Branches/returns/nullability, purity census, literal catalogue, data contracts |
| **Business intent** | `propose`, `candidate`, `logic`, `business-doc`, `connect` | Generate/review business-logic candidates; render confirmed docs |
| **Porting** | `port-coverage`, `route-coverage`, `graph-equiv`, `feature-pack`, `schema-index` | Compare rewrite inventory and structure (not behavioral equivalence) |

> Read-only commands never mutate your source. `dead-code`, `similar`, `select-tests` etc. **report** — they never delete or run anything on your behalf.

## Language support

| Tier | Mechanism | Languages |
| --- | --- | --- |
| Breadth (default) | In-process **tree-sitter** | Rust, TypeScript, Python, Go, Java, C, C++, Swift, C#, Ruby, PHP, Kotlin |
| Dart | Bundled **analyzer sidecar** (domain-aware: Riverpod / Hive / navigation / IAP) | Dart |
| Docs | Markdown / RST / AsciiDoc / requirements / ADR | `.md`, `.mdx`, `.rst`, `.adoc` |

Select languages in `.groundgraph.yaml` (the unified `languages:` selector) and re-run `groundgraph index`.

### Optional precision overlay (SCIP)

For precise `Calls`/`References` edges, GroundGraph will auto-invoke an installed SCIP indexer per language during `index` and ingest the result. This is **optional** — without it you still get the full structural graph.

| Language | Indexer | Install |
| --- | --- | --- |
| Rust | `rust-analyzer scip` | `rustup component add rust-analyzer` |
| Go | `scip-go` | `go install github.com/sourcegraph/scip-go/cmd/scip-go@latest` |
| TypeScript | `scip-typescript` | `npm i -g @sourcegraph/scip-typescript` |
| Python | `scip-python` | `npm i -g @sourcegraph/scip-python` |

A missing or failing indexer is a clear, non-fatal "structure-only" note — never an error. Point GroundGraph at a specific binary with `GROUNDGRAPH_SCIP_<LANG>_BIN` (e.g. `GROUNDGRAPH_SCIP_RUST_BIN`).

> **Note for Rust repos with a pinned toolchain:** the `rust-analyzer` rustup proxy resolves against your repo's `rust-toolchain.toml`. If that toolchain lacks the component, run `rustup component add rust-analyzer` (for that toolchain) or set `GROUNDGRAPH_SCIP_RUST_BIN`.

## MCP integration

`groundgraph-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server that exposes the graph (search, subgraph, impact, context packs, dead-code, …) to AI agents. It speaks **MCP over stdio** (the standard local-server transport — not SSE/HTTP), so point any stdio-capable MCP client at the binary:

```jsonc
{
  "mcpServers": {
    "groundgraph": {
      "type": "stdio",
      "command": "groundgraph-mcp",
      "args": ["--repo-root", "/path/to/your/repo"]
    }
  }
}
```

Prepare the repository first:

```bash
groundgraph --repo-root /path/to/your/repo init
groundgraph --repo-root /path/to/your/repo index
```

Or let GroundGraph write supported agent config for you:

```bash
# Project-local MCP config for Cursor and Claude Code.
groundgraph --repo-root /path/to/your/repo install --agent cursor,claude

# Codex CLI has no project-local MCP config; install it globally.
groundgraph --repo-root /path/to/your/repo install --location global --agent codex
```

Run `groundgraph --repo-root /path/to/your/repo watch` during active work to poll repository files and re-run `index` after debounced changes. Generated/cache directories such as `.groundgraph/`, `.git/`, `target/`, `node_modules/`, `build/` and `dist/` are ignored.

The server advertises seven tools: `search_graph`, `get_subgraph`, `explain_symbol`, `impact`, `dead_code`, `context_pack`, and `check_drift`. For agent reviews of uncommitted tracked changes, call `impact` with `worktree: true` so the MCP path matches `groundgraph impact --worktree`.

See [GroundGraph for agents and MCP clients](docs/agent-mcp.md) for copyable client config, tool-selection guidance, and recommended agent policy.

## Configuration

`groundgraph init` writes a `.groundgraph.yaml` you can edit. Key sections:

```yaml
storage:
  path: .groundgraph/graph.db   # the graph cache (rebuildable)
docs:
  paths: [docs, specs, adr]   # where to find docs/requirements
  include: ["**/*.md", "**/*.mdx", "**/*.rst", "**/*.adoc"]
languages:                    # the unified, canonical language selector
  - id: rust
    paths: [crates]           # roots to scan for this language
enrichment:
  scip: true                  # auto-invoke SCIP indexers when present
  analyzer: true              # Dart analyzer sidecar (when Dart is configured)
```

> The top-level `languages:` list is the canonical selector. The older
> `treesitter.languages: [rust]` form still works as a **backward-compatible
> alias**, but only when `languages:` is absent — don't set both (a present
> `languages:` clears the alias during normalisation).

## How it works

```
crates/
├── groundgraph-core      # graph domain model: nodes, edges, evidence, ids
├── groundgraph-store     # SQLite store + migrations (the .groundgraph/graph.db)
├── groundgraph-engine    # indexers, scanners, search, analyses (the brains)
├── groundgraph-lang-dart # Dart language support
├── groundgraph-cli       # the `groundgraph` CLI
└── groundgraph-mcp      # the `groundgraph-mcp` server
```

`index` runs structural passes (tree-sitter / Dart) first, then an optional SCIP overlay binds precise edges onto the symbols that already exist. Read commands open the store and query the graph — they idempotently ensure performance indexes on open, so queries stay fast even right after a binary upgrade.

## Development

```bash
cargo fmt --all                                   # format
cargo clippy --workspace --all-targets -- -D warnings   # lint (zero-warning policy)
cargo test --workspace                            # ~1000+ tests
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

- The toolchain is pinned in [`rust-toolchain.toml`](rust-toolchain.toml); CI (`.github/workflows/ci.yml`) enforces fmt + clippy (`-D warnings`) + tests + rustdoc on every push.
- **Test-driven:** new behavior starts with a failing test, then the minimal code to pass it.
- Hand-rolled scanners are guarded by `proptest` totality tests (arbitrary UTF-8 → no panic, deterministic).
- Acceptance is judged by **real command output**, not prose.
- Release and crates.io checks are documented in [`docs/publishing.md`](docs/publishing.md).

## Contributing

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md). Please keep the zero-warning policy and write a failing test first.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

### Migration review gate

Use [the migration workflow](docs/migration-workflow.md) to prepare a source-pinned work package, record many-to-many mappings, and check current regression evidence. `port-coverage` and `graph-equiv` are inventory aids, not acceptance gates.
