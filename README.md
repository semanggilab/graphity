<div align="center">

# Graphity

**A local-first unified knowledge graph engine by Semanggi.**

Graphity connects source code, documents, requirements, concepts, architecture and tests into one evidence-linked graph, so AI agents and humans get *grounded*, traceable context instead of guesses. It never edits the sources it indexes.

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust](https://img.shields.io/badge/rust-1.96-orange.svg)](rust-toolchain.toml)

**English** · [简体中文](README.zh-CN.md) · [Bahasa Indonesia](README.id-ID.md)

> **Status: preparing v1.0.0.** Published binaries are available on [GitHub Releases](https://github.com/semanggilab/graphity/releases). Graphity is built on the GroundGraph foundation (see [Credits](#credits-and-upstream)). Repository-mode configuration and data use `.graphity.yaml` and `.graphity/`.

**Documentation:** see the [documentation index](docs/README.md) for all guides, ADRs and reference documents.

</div>

---

---

## What is Graphity?

Most tools index only code, or only documents. Graphity builds **one** knowledge graph over everything a project is made of, and answers *"what is this for, what proves it, and how fresh is that answer?"*

### Core concepts

- **Workspace** — the mandatory isolation boundary. One logical graph database per workspace; there is no implicit cross-workspace retrieval. Workspace-mode runtime data lives under `~/.graphity/` (`$GRAPHITY_HOME`), outside indexed repositories.
- **Project and source** — a workspace contains projects; a project has sources (code repositories, documentation folders, mixed). A source can be shared by the whole workspace. Omitting `--project` searches all authorised projects and shared sources; project and source filters intersect.
- **Graph of nodes and edges** — files, sections, symbols, requirements, concepts, tests and more (nodes), connected by calls, references, implements, verifies, documents and similar relationships (edges), stored in SQLite with FTS5 full-text search.
- **Provenance and evidence** — every claim keeps its source, revision, freshness and coverage. Deterministic, declared and inferred claims are kept distinct; an inferred link or a linked test is never presented as verified implementation or a passing test.
- **Incremental by design** — changes are tracked per file and per section. An update with no changes calls no extractor and no model; stale or partial results stay visibly stale or partial.
- **Structural first, semantic when warranted** — structural extraction (e.g. tree-sitter, document parsers) always runs first. Optional model-assisted extraction produces grounded *candidates* under budgets and policy, never facts, and untrusted content is treated as data, not instructions.
- **Local-first and non-invasive** — exact, FTS/BM25 and graph search are the defaults; embeddings/RAG are not required. Graphity does not edit indexed source files or Git state.

### Architecture

```mermaid
flowchart TD
  subgraph IF["Interfaces"]
    CLI["CLI"]
    MCP["MCP (stdio)"]
    API["REST / Rust SDK"]
  end
  CLI --> SVC
  MCP --> SVC
  API --> SVC
  SVC["Service layer<br/>workspace scope + authorization"] --> REG[("registry.sqlite<br/>workspaces, projects, sources")]
  SVC --> Q["Query service<br/>exact + FTS/BM25 + graph"]
  SVC --> J["Ingest coordinator<br/>delta detection, budgets"]
  J --> S["Structural extractors<br/>documents, tree-sitter"]
  J -.-> W["Optional semantic worker<br/>bounded, validated"]
  S --> N["Normalizer<br/>canonical identity, schema check"]
  W -.-> N
  N --> R["Resolver<br/>evidence, contradictions"]
  R --> D["Delta writer<br/>single writer, atomic"]
  D --> DB[("graph.sqlite + FTS5<br/>one per workspace")]
  Q --> DB
  classDef planned stroke-dasharray: 5 5
```

How to read it (solid lines exist today; dashed lines are optional or planned):

- **Interfaces** — the CLI and the stdio MCP server call the same service layer. REST and the Rust SDK are available.
- **Registry** — a small SQLite file listing workspaces, projects and sources; it holds metadata only. Every request is bound to one workspace before any retrieval.
- **Ingest path** — the coordinator detects file/section deltas, structural extractors run first, and an optional bounded semantic worker adds *candidates* only. Extractors return typed batches; they never write the graph.
- **Normalize → resolve → write** — identities are canonicalized, relationships and evidence are reconciled (contradictions are flagged, not merged), and a single writer per workspace commits atomically with FTS updates. A generation is published only after a successful commit.
- **Query** — reads only committed snapshots, applies scope first, and returns bounded results with freshness and evidence.

### Combining GroundGraph and Graphify

<p align="center"><img src="docs/images/graphity-arch-1.svg" alt="Graphity builds on GroundGraph for structural extraction and adopts the semantic-extraction concept from Graphify." width="420"></p>

Graphity merges two ideas into one engine:

- **From GroundGraph** — structural extraction in native Rust (tree-sitter, document scanners), the evidence-linked SQLite graph, search and impact analysis. This is the code foundation Graphity is built on.
- **From Graphify** — the concept of *semantic extraction*: using a model to pull concepts and relationships out of prose-like content. Graphity adopts the concept behind a provider adapter. Model output is always a grounded *candidate*, never a fact, and runs under budgets and policy.

A unified relationship resolver then links code, documents, requirements and tests, and an incremental delta engine persists only what changed. No Graphify code or API is integrated or audited yet; today only generic local command workers are supported.

### Layers

<p align="center"><img src="docs/images/graphity-arch-2.svg" alt="Graphity: an extension layer on the GroundGraph foundation, targeted as a drop-in replacement for GroundGraph." width="420"></p>

Graphity is built on the GroundGraph foundation and adds its own extension layer. The crates and binaries use Graphity names; drop-in compatibility is a goal, not a verified claim.

- **Graphity Extension Layer** — workspace and project management, the incremental delta controller, cross-project relationship resolution, query scope and access control, and revision views for indexed repositories.
- **GroundGraph Foundation** — core model and evidence, code and document extraction, analysis and search, requirement tracing, and test/impact analysis.
- **Storage** — one SQLite knowledge graph per workspace with FTS5 and evidence.

Interfaces include CLI, MCP, REST and the Rust SDK. The first diagram lists "SQLite / LadybugDB" as storage; SQLite + FTS5 is the only authoritative store in the current plan, and an alternative graph store is not committed.

### Roadmap

| Stage | Target | Scope |
|---|---|---|
| T1 | v0.1.0 | Workspace/project/source model, SQLite + FTS5, text and structured documents, code structure, semantic extraction, file and section deltas, reconciliation, CLI and MCP, backup/restore |
| T2 | v0.2.0 | PDF/Office/media, concurrent branch/worktree views of indexed projects, history, deeper engineering intelligence |
| T3 | v1.0.0 | Provider ecosystem, production security, observability, on-demand visualization, installer, REST and public SDK |

T1–T3 development is complete and shipped: v1.0.0 (2026-12-09), v1.0.1 and
v1.0.2 (2026-12-10) are published on the
[releases page](https://github.com/semanggilab/graphity/releases). Guides cover [documents and media](docs/graphity-office-media.md), [revision views](docs/graphity-revision-views.md), [history](docs/graphity-history.md), [engineering intelligence](docs/graphity-intelligence.md), and [integration](docs/graphity-integration.md).

### Current status of code and claim ingestion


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
Reconciliation state is queryable through the CLI (`graphity query`, `check`,
`logic`) and the MCP tools; the low-level reconciliation API itself remains
internal to the engine.

### Inherited code-intelligence capabilities

Most "code intelligence" tools answer *"where is this symbol?"*. Graphity also answers *"what is this code **for**, and what proves it?"*

It indexes your repository into a SQLite graph of **nodes** (symbols, files, docs, requirements, tests, routes, DB tables…) and **edges** (calls, references, implements, verifies, persists…), where edges retain available **evidence and provenance**. On top of that graph it offers code search, impact analysis, dead-code detection, behavioral-fact extraction, and an AI **propose → human confirm** workflow for capturing business logic.

- **Non-invasive (zero write-back).** Graphity never edits, annotates, or commits to your code. Index caches use the configured workspace. Human declarations and migration work packages need separate versioned retention; they are not disposable caches.
- **Evidence and candidates stay distinct.** Heuristic calls are stored as candidate/proposed with provenance and confidence. Unresolved calls are not yet exhaustively inventoried; a missing edge does not prove absence.
- **AI proposes, humans confirm.** Business-logic candidates are generated from code/doc/test facts and only become authoritative after a human review step.
- **Tiered, multi-language.** A fast in-process tree-sitter backend covers breadth (Rust, TypeScript, Python, Go, Java, C, C++, Swift, C#, Ruby, PHP, Kotlin) plus a Dart analyzer sidecar; an *optional* SCIP/LSP overlay adds precise call/reference edges where you want them.

> Graphity is **not** a faster grep. It is the layer above retrieval: intent alignment, traceability, and doc/code drift. It self-hosts — Graphity indexes its own Rust source.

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

### Quick install (Linux and macOS)

```bash
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh
```

The script downloads the latest release archive for your platform (Linux x86_64 or aarch64, macOS universal), verifies its SHA-256 checksum, unpacks it into `~/.local/opt/graphity/<version>/` and links `graphity` and `graphity-mcp` into `~/.local/bin`. It needs no root access and never edits your shell profile; if `~/.local/bin` is not on your `PATH`, it prints the line to add. Runtime data stays in `~/.graphity`, outside the install directory.

#### Windows (x86_64)

Windows ships as a zip of the same release, built on the GitHub-hosted `windows-latest` runner and attached to every release as `graphity-<version>-windows-x86_64.zip` (+ `.sha256`): download it from the release page, verify the checksum (`Get-FileHash`), extract anywhere and add the extracted `bin\` directory to your `PATH`. Run `graphity.exe` / `graphity-mcp.exe` directly — there is no installer script or shell wrapper on Windows, and runtime data lives in `%USERPROFILE%\.graphity`. Inside WSL2 (Ubuntu), use the POSIX installer above with the Linux x86_64 archive instead. The Windows build is not code-signed.

Pin a version, or change the locations, with arguments and environment variables:

```bash
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh -s -- v1.0.0
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | GRAPHITY_INSTALL_DIR=/opt/graphity GRAPHITY_BIN_DIR=/usr/local/bin sh
```

The pinned v1.0.0 example becomes available after that release is published. `GRAPHITY_VERSION`, `GRAPHITY_INSTALL_DIR`, `GRAPHITY_BIN_DIR` and `GRAPHITY_REPO` are supported; an existing `graphity` in the bin directory that this installer did not create is never replaced unless you set `GRAPHITY_FORCE=1`. Read the [installer script](scripts/install.sh) before piping it to a shell, or download a release archive and its `.sha256` file from [GitHub Releases](https://github.com/semanggilab/graphity/releases) and verify it yourself.

Upgrades are side-by-side: every version installs into its own
`~/.local/opt/graphity/<version>/` directory and the `bin` links move to the
newest one. If a fresh install fails its post-install version check, the
installer automatically restores the previous directory (rollback), so a
broken download never takes the working install down. `GRAPHITY_LOCAL_DIST`
installs from a local directory that mirrors the release layout (offline
machines and CI). Packages carry the license notices (`LICENSE-MIT`,
`LICENSE-APACHE`, `THIRD_PARTY_NOTICES.md`); validate an install offline with
the same installer and a local dist.

To remove the installed binaries, run `graphity uninstall` (it only prints the
plan) and then `graphity uninstall --yes`. It deletes every version under the
install directory and the `graphity` / `graphity-mcp` links that point into it;
it keeps foreign binaries, `~/.graphity` runtime data, per-repository
`.graphity/` directories and installed agent skills. Use `--install-dir` and
`--bin-dir` (or `GRAPHITY_INSTALL_DIR` / `GRAPHITY_BIN_DIR`) for custom layouts.

### Build from source

Graphity is a Rust workspace (a `rust-toolchain.toml` pins the exact toolchain). Cargo package names and directories use `graphity-*`; Rust libraries (`graphity_*`) and the `graphity` / `graphity-mcp` executables use the same names:

```bash
git clone git@github.com:semanggilab/graphity.git
cd graphity

# Install the CLI (`graphity`) and the MCP server (`graphity-mcp`).
# `--locked` honours the committed Cargo.lock so the build is reproducible.
cargo install --locked --path crates/graphity-cli
cargo install --locked --path crates/graphity-mcp   # optional, for AI agents

# …or just build the binaries into target/release/
cargo build --release
```

## Quickstart

For the complete documentation index, see [docs/README.md](docs/README.md).

Install the bundled skill for Codex, Claude Code, Kilo Code and OpenCode with
`graphity install --skill --location global`. Use `--agent codex,claude,kilo,opencode,agents`
to select clients, `--location local` for project skills, and `--dry-run` to
preview the destination. The skill uses the CLI by default. For MCP access,
configure the client using the [agent MCP guide](docs/agent-mcp.md) and ask
the agent to use MCP. Existing customized skill files are preserved.
To install through MCP, start `graphity-mcp --graphity` with the server-side
environment variable `GRAPHITY_MCP_ALLOW_SKILL_INSTALL=1`, then call
`install_skill` with `{"agent":"codex"}`. Supported agent values are `codex`,
`claude`, `kilo`, `opencode`, and `agents`. The `agents` target uses
`.agents/skills/graphity` under the project or user home. Set `dry_run` to `true` to preview the path.
The tool installs into the server user's home directory.

```bash
cd /path/to/your/repo

graphity init                    # create .graphity.yaml + .graphity/graph.db
graphity index                   # index docs + code into the graph
graphity install --agent cursor,claude # write local MCP config for agents
graphity watch                   # re-index when repository files change

graphity search "parse sql tables" # ranked, evidence-backed hits
graphity dead-code                 # unreachable symbols, with reasons
graphity trace UserController      # full downstream chain of an endpoint
graphity propose                   # AI business-logic evidence pack (+ prompt)
graphity dashboard                 # one-file offline HTML management panel
```

Repository-mode graph data lives under `.graphity/`. This directory can also contain human declarations and candidates that must be retained separately. `graphity install` may write agent configuration files such as `.cursor/mcp.json` or `.mcp.json`, but Graphity never annotates or rewrites your source files.

## Use as a Rust library

Graphity can also be embedded from Rust. Applications should depend on the
engine crate and import the curated `prelude`; lower-level modules are public
for advanced integrations, but `prelude` is the recommended external surface
for application integrations.

```toml
[dependencies]
anyhow = "1"

# Git dependency (no crates.io release):
graphity-engine = { git = "https://github.com/semanggilab/graphity", package = "graphity-engine" }

```

```rust
use graphity_engine::prelude::*;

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

- `graphity-core` — graph model, evidence and language batch types.
- `graphity-store` — SQLite-backed graph store.
- `graphity-engine` — high-level workflows for init, index, search, checks,
  impact, context packs and analysis reports.

## Graphity workspace onboarding (Beta)

Build and run the pinned Rust workspace (`cargo build --locked -p
graphity-cli`) or use an independently verified binary. Create the registry
outside your source directory; `$GRAPHITY_HOME` defaults to `~/.graphity` and
must be private to the current user. For example:

```sh
graphity workspace create my-workspace
graphity project add --workspace my-workspace my-project
graphity source add --workspace my-workspace --project my-project \
  --name docs --path /absolute/path/to/docs --kind documentation
graphity ingest --workspace my-workspace --source docs --mode structural
graphity query --workspace my-workspace --verify-freshness "search terms"
```

Omit `--project` when adding a source to make it shared within the workspace.
Supported source kinds are `documentation`, `code`, and `mixed` (default).
The query reports partial coverage when a bounded freshness check cannot fully
inspect the source. Model workers are optional and never called by this example.

## Graphity ingest (Beta)

`graphity ingest --workspace <ws> --source <source> [--json]` incrementally
indexes the text and structured documents (Markdown, text, HTML, JSON, YAML,
TOML, XML, SQL) of a source registered in the Graphity registry
(`$GRAPHITY_HOME` or `~/.graphity/registry.sqlite`; the graph lives under
`~/.graphity/`, never inside the indexed repository). A second run with no
changes extracts nothing and publishes no new generation. Symlinks are not
followed, oversized files are skipped, and a file that changes between scan and
extraction stays stale and is retried. PDF, DOCX, PPTX and XLSX files are
indexed with page/slide/sheet/table anchors; images, audio and video record header
facts, and content analysis needs an explicit worker and `--media-consent`
(see [docs/graphity-office-media.md](docs/graphity-office-media.md)).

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
given. Configured workers run under an OS sandbox: network socket creation is
denied unless `--worker-network` is passed, and filesystem writes are denied
unless `--worker-write-root DIR` (repeatable) grants a directory. Enforcement
is fail-closed — a worker whose permissions cannot be enforced on the current
platform is not started. Repository-scoped code indexers (`index`, `schema-index`, ...)
use `.graphity/`. Graphify has not been audited, so only generic command workers are supported.

`graphity query --workspace <ws> [--project <project>] [--source <source>]
[--limit N] [--max-depth N] [--cursor <cursor>] [--verify-freshness] <query>` searches the registered
workspace and emits JSON. Project and source filters intersect; shared sources
are included with a project unless a source filter excludes them. Results and
traversal are bounded, evidence IDs are scope-filtered, and cursors are tied to
the query scope and graph generation. The same service is available through the
MCP `query_graph` tool when running `graphity-mcp --graphity`; that mode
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

With writers stopped where practical, run `graphity backup --workspace <ws>
<new-bundle-directory>` to snapshot that workspace's registry metadata and graph,
including declarations and committed WAL data. The destination must not exist;
it is created with owner-only permissions. Backup takes SQLite writer locks and
fails if they cannot be acquired. It excludes source files and other workspaces.
Treat the bundle as sensitive: permissions do not encrypt it.

To encrypt a bundle at rest, add `--passphrase-env VAR` to `backup` (and the
same flag to `restore`). The passphrase is read from that environment variable —
never from argv, where process listings would leak it — and must be non-empty.
An encrypted bundle (manifest version 2) stores only age ciphertext (scrypt key
derivation, ChaCha20-Poly1305 authenticated encryption) with owner-only
permissions; no plaintext database remains on disk. The manifest keeps checksums
of the plaintext databases, so a restore verifies exactly what it decrypts, and
a wrong or missing passphrase leaves no destination directory behind. Losing the
passphrase makes the bundle unreadable — there is no recovery path. Plain
bundles (manifest version 1) keep working unchanged and must be restored without
the flag. Retention treats encrypted bundles like plain ones and only ever
removes complete bundles of the same workspace.

    export GRAPHITY_BACKUP_PASSPHRASE='...'
    graphity backup --workspace my-workspace --passphrase-env GRAPHITY_BACKUP_PASSPHRASE /new/bundle-dir
    graphity restore /new/bundle-dir --passphrase-env GRAPHITY_BACKUP_PASSPHRASE /new/home-dir


Run `graphity restore <bundle-directory> <new-home-directory>` to restore to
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

Run `graphity --help` (or `graphity <command> --help`) for the full, authoritative list. The most-used commands:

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

Select languages in `.graphity.yaml` (the unified `languages:` selector) and re-run `graphity index`.

### Optional precision overlay (SCIP)

For precise `Calls`/`References` edges, Graphity will auto-invoke an installed SCIP indexer per language during `index` and ingest the result. This is **optional** — without it you still get the full structural graph.

| Language | Indexer | Install |
| --- | --- | --- |
| Rust | `rust-analyzer scip` | `rustup component add rust-analyzer` |
| Go | `scip-go` | `go install github.com/sourcegraph/scip-go/cmd/scip-go@latest` |
| TypeScript | `scip-typescript` | `npm i -g @sourcegraph/scip-typescript` |
| Python | `scip-python` | `npm i -g @sourcegraph/scip-python` |

A missing or failing indexer is a clear, non-fatal "structure-only" note — never an error. Point Graphity at a specific binary with `GROUNDGRAPH_SCIP_<LANG>_BIN` (e.g. `GROUNDGRAPH_SCIP_RUST_BIN`).

> **Note for Rust repos with a pinned toolchain:** the `rust-analyzer` rustup proxy resolves against your repo's `rust-toolchain.toml`. If that toolchain lacks the component, run `rustup component add rust-analyzer` (for that toolchain) or set `GROUNDGRAPH_SCIP_RUST_BIN`.

## MCP integration

`graphity-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server that exposes the graph (search, subgraph, impact, context packs, dead-code, …) to AI agents. It speaks **MCP over stdio** (the standard local-server transport — not SSE/HTTP), so point any stdio-capable MCP client at the binary:

```jsonc
{
  "mcpServers": {
    "graphity": {
      "type": "stdio",
      "command": "graphity-mcp",
      "args": ["--repo-root", "/path/to/your/repo"]
    }
  }
}
```

Prepare the repository first:

```bash
graphity --repo-root /path/to/your/repo init
graphity --repo-root /path/to/your/repo index
```

Or let Graphity write supported agent config for you:

```bash
# Project-local MCP config for Cursor and Claude Code.
graphity --repo-root /path/to/your/repo install --agent cursor,claude

# Codex CLI has no project-local MCP config; install it globally.
graphity --repo-root /path/to/your/repo install --location global --agent codex
```

Run `graphity --repo-root /path/to/your/repo watch` during active work to poll repository files and re-run `index` after debounced changes. Generated/cache directories such as `.graphity/`, `.git/`, `target/`, `node_modules/`, `build/` and `dist/` are ignored.

The server advertises seven tools: `search_graph`, `get_subgraph`, `explain_symbol`, `impact`, `dead_code`, `context_pack`, and `check_drift`. For agent reviews of uncommitted tracked changes, call `impact` with `worktree: true` so the MCP path matches `graphity impact --worktree`.

See [Graphity for agents and MCP clients](docs/agent-mcp.md) for copyable client config, tool-selection guidance, and recommended agent policy.

## Configuration

`graphity init` writes a `.graphity.yaml` you can edit. Key sections:

```yaml
storage:
  path: .graphity/graph.db   # the graph cache (rebuildable)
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
├── graphity-core      # graph domain model: nodes, edges, evidence, ids
├── graphity-store     # SQLite store + migrations (the .graphity/graph.db)
├── graphity-engine    # indexers, scanners, search, analyses (the brains)
├── graphity-lang-dart # Dart language support
├── graphity-cli       # the `graphity` CLI
└── graphity-mcp      # the `graphity-mcp` server
```

`index` runs structural passes (tree-sitter / Dart) first, then an optional SCIP overlay binds precise edges onto the symbols that already exist. Read commands open the store and query the graph — they idempotently ensure performance indexes on open, so queries stay fast even right after a binary upgrade.

## Development

Documentation index: [`docs/README.md`](docs/README.md).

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

## Credits and upstream

Graphity is built on **[GroundGraph](https://github.com/kyanosq/groundgraph)** by The GroundGraph Authors, which provides the Rust graph foundation: the core graph model, SQLite store, tree-sitter indexers, search, MCP server and much of the CLI. The semantic-extraction concept comes from Graphify (no Graphify code is included). Graphity extends it with the workspace/project/source model, source-scoped ingest, document and semantic extraction, and provenance-first reconciliation. We are grateful to the GroundGraph authors; upstream copyright and license notices are preserved (see `LICENSE-MIT`, `LICENSE-APACHE`). Upstream changes are tracked through a fetch-only `upstream` remote. Graphity is an independent project and is not endorsed by the GroundGraph authors.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option — the same license as GroundGraph. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

### Migration review gate

Use [the migration workflow](docs/migration-workflow.md) to prepare a source-pinned work package, record many-to-many mappings, and check current regression evidence. `port-coverage` and `graph-equiv` are inventory aids, not acceptance gates.
