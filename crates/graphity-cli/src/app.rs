// Graphity CLI entry point.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

mod commands;
mod env;
mod exit_code;
mod logging;

#[derive(Debug, Parser)]
#[command(
    name = "graphity",
    version,
    about = "Graphity builds an evidence-backed context graph for AI coding."
)]
struct Cli {
    /// Repository root that hosts `.graphity.yaml` and `.graphity/`.
    #[arg(long, global = true, default_value = ".")]
    repo_root: PathBuf,

    /// Increase diagnostic verbosity: `-v`=info, `-vv`=debug (default warn).
    /// `RUST_LOG` overrides this. Output goes to stderr (#127).
    #[arg(short = 'v', long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    /// Reduce diagnostic output to errors only (overrides `-v`, overridden by
    /// `RUST_LOG`). Output goes to stderr (#127).
    #[arg(short = 'q', long, global = true, action = clap::ArgAction::SetTrue)]
    quiet: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialise a Graphity workspace: create `.graphity.yaml` and `.graphity/graph.db`.
    Init,
    /// Install Graphity MCP config for local or global AI agents.
    Install(InstallArgs),
    /// Remove the Graphity binaries installed by scripts/install.sh from this
    /// machine. Runtime data (~/.graphity), repository .graphity/ directories
    /// and agent skills are kept. Without --yes it only prints the plan.
    Uninstall(UninstallArgs),
    /// Index docs and code into the graph store.
    #[command(long_about = "Index docs and code into the graph store.\n\nExamples:\n  graphity index\n  graphity index --docs-only\n  graphity index --fail-on-partial=false")]
    Index(IndexArgs),
    /// Watch repository files and re-index when the graph may be stale.
    Watch(WatchArgs),
    /// Resolve a requirement into docs, implementation and tests.
    Slice(SliceArgs),
    /// Report which requirements, docs and tests are affected by a git diff.
    #[command(long_about = "Report which requirements, docs and tests are affected by a git diff.\n\nExamples:\n  graphity impact\n  graphity impact --base main --head HEAD --format json")]
    Impact(ImpactArgs),
    /// Run consistency checks (broken links, missing linked test, orphan REQ).
    Check(CheckArgs),
    /// Produce an agent-ready context pack for a requirement.
    Context(ContextArgs),
    /// Bridge AI candidate links into the confirmed graph.
    Connect(ConnectArgs),
    /// Index job metrics (T3.03): status, origin, scoped errors. Reads the
    /// repo-local graph database, or `--workspace` for a registry workspace.
    Jobs(JobsArgs),
    /// Operations audit trail (T3.03): identifiers only, newest first.
    Audit(AuditArgs),
    /// Export the current graph store to a portable bundle.
    Export(ExportArgs),
    /// Render the graph as JSON, Mermaid, or self-contained HTML.
    Graph(GraphArgs),
    /// Review AI business candidates: list / show / review.
    Candidate(CandidateArgs),
    /// Emit a business-logic confidence report (confirmed / candidate / stale / missing, ...).
    Logic(LogicArgs),
    /// Business-module evidence pack — aggregates code/doc/test facts per business module and
    /// produces the evidence + prompts for generating `business_logic.yaml` candidates (non-invasive, read-only graph).
    Propose(ProposeArgs),
    /// Business-logic documentation — renders confirmed business candidates together with evidence
    /// parsed from the graph (code/docs/tests/signals) into a readable business document (second half of the pipeline).
    #[command(name = "business-doc")]
    BusinessDoc(BusinessDocArgs),
    /// Code-graph search — a code-aware replacement for `grep`.
    #[command(long_about = "Code-graph search — a code-aware replacement for `grep`.\n\nExamples:\n  graphity search \"login auth\"\n  graphity search --code \"authService.signIn(email)\" --json")]
    Search(SearchArgs),
    /// Dead-code report — flags code symbols unreachable from any entry point.
    /// Never deletes any files.
    #[command(name = "dead-code")]
    DeadCode(DeadCodeArgs),
    /// Similar-code candidates — structural fingerprint comparison (P18 tier 1).
    /// Reports clusters of structurally identical functions / methods; never merges or deletes anything.
    Similar(SimilarArgs),
    /// Test selection — given a diff, lists the tests that should run (P19).
    /// Never executes tests; only produces a list with reasons / confidence.
    #[command(name = "select-tests")]
    SelectTests(SelectTestsArgs),
    /// Feature clustering — heuristically groups feature clusters in the code graph (P19).
    /// A browsing entry point only; not an authoritative feature partition.
    Features(FeaturesArgs),
    /// Graph snapshot diff — compares two `.graphity/graph.db` files (P19).
    /// The caller stores the base / head graph files (CI artefacts, etc.).
    #[command(name = "graph-diff")]
    GraphDiff(GraphDiffArgs),
    /// AI clarification pack — lists graph facts that need human / agent confirmation (P19).
    Questions(QuestionsArgs),
    /// Dashboard — aggregates overview / business modules / feature clusters / checks / dead code /
    /// open questions / purity into one self-contained offline HTML file, ready to open in a browser.
    Dashboard(DashboardArgs),
    /// Behavior-fact extraction (P24) — deterministically extracts branch / loop /
    /// return / comparison / null / throw / await counts and "decision evidence lines" from every code symbol body, with purity annotations.
    /// Use it to fill in behaviour the graph does not capture when refactoring / porting.
    Facts(FactsArgs),
    /// Node purity census (P24) — pure / impure / unknown counts + side-effect reasons
    /// (io / async / ui / time / randomness / global_mutation)。
    Purity(PurityArgs),
    /// Constants / literals catalogue (P24) — aggregates int / float / string / bool /
    /// char literals from code bodies by value (occurrence count descending) and locates every occurrence of each magic value.
    /// Use it to replicate key constants without missing any when porting / refactoring.
    Constants(ConstantsArgs),
    /// Data-contract view (P24) — extracts `CREATE TABLE` persistence schemas (from strings)
    /// and `obj['key'] ?? default` serialization key maps. Use it to align
    /// DB structure with the JSON wire format / defaults when porting.
    Contract(ContractArgs),
    /// Name-matching ledger (P24) — compares the "source" and "target" graph.db files by symbol name,
    /// reporting name matches / missing / target-only. Does not verify business behaviour; not a migration acceptance test.
    #[command(name = "port-coverage")]
    PortCoverage(PortCoverageArgs),
    /// Route-porting coverage (P26) — compares http_route entries between the "consumer" (client graph.db)
    /// and the "server" (rewritten graph.db) by normalized route path, reporting served / missing / server-only,
    /// with per-service coverage (first path segment). Answers "the client expects these endpoints — which
    /// ones does the rewritten backend still miss". The match key defaults to the last 2 segments (controller/action) to tolerate gateway prefix differences.
    #[command(name = "route-coverage")]
    RouteCoverage(RouteCoverageArgs),
    /// Graph structure comparison (P24+) — scopes the "same business slice" in the source/target graph.db files
    /// by path globs and quantifies node counts (by kind/family), internal edge counts and name coverage.
    /// The JSON output is for reviewing structural differences; matching names and counts does not prove business-behaviour equivalence.
    #[command(name = "graph-equiv")]
    GraphEquiv(GraphEquivArgs),
    /// Index database table structure (P25) — scans .sql CREATE TABLE statements and Java entity
    /// @TableName/@Table annotations, writing "tables (with columns)" into graph.db as DbTable nodes
    /// for graph-equiv to compare tables/columns; does not verify SQL or business-behaviour equivalence.
    #[command(name = "schema-index")]
    SchemaIndex(SchemaIndexArgs),
    /// Graphity: incrementally index a registered source's text/structured
    /// documents into the workspace graph under ~/.graphity (optional bounded
    /// semantic worker; external workers are denied unless explicitly allowed).
    #[command(name = "ingest")]
    Ingest(IngestArgs),
    /// Search the indexed graph of one registered workspace.
    Query(QueryArgs),
    /// Create a Graphity workspace.
    Workspace(WorkspaceArgs),
    /// Add a project to a Graphity workspace.
    Project(ProjectArgs),
    /// Register a source root.
    Source(SourceArgs),
    /// Back up one workspace to a new private directory.
    Backup(BackupArgs),
    /// Historical snapshots of a source: create, list, diff, query, retention (T2.04).
    Snapshot(commands::snapshot::SnapshotArgs),
    /// Traceability coverage, drift, conservative test selection, architecture and security checks (T2.05).
    Intel(commands::intel::IntelArgs),
    /// Orchestrator status event for a workspace (poll with --since-generation).
    Events(commands::orchestrate::EventsArgs),
    /// Verification controller: gate a task's requirements and select checks (never runs tests).
    VerifyPlan(commands::orchestrate::VerifyPlanArgs),
    /// Brownfield onboarding: inspect a repository read-only and propose (or --apply) source registration.
    Onboard(commands::orchestrate::OnboardArgs),
    /// Release integration: gate, pin an immutable snapshot and emit a release evidence manifest.
    Release(commands::orchestrate::ReleaseArgs),
    /// Restore a verified backup into a new isolated home.
    Restore(RestoreArgs),
    /// Test suggestions from facts (P24) — based on branch / comparison / null / throw / purity +
    /// constant boundaries, produces a deterministic unit-test list per symbol (branch-heavy symbols first). Never writes tests.
    #[command(name = "suggest-tests")]
    SuggestTests(SuggestTestsArgs),
    /// One-shot slice export (P24) — bundles everything one feature needs (selected by path prefix
    /// or requirement id): symbols + behavior facts, internal/external dependency edges, constants,
    /// data contracts and test suggestions, as one self-contained JSON package an agent can rewrite from without re-reading the repo.
    #[command(name = "feature-pack")]
    FeaturePack(FeaturePackArgs),
    /// Command usage statistics (P26) — aggregates `.graphity/stats.jsonl`: per-command call counts /
    /// total+average+max duration / failures / accumulated metrics (nodes/returns/coverage). Every command
    /// run appends a record automatically.
    Stats(StatsArgs),
    /// Endpoint -> whole graph (P27) — from one endpoint/symbol, follows call/reference/persistence edges
    /// into a forward transitive closure and outputs the full controller→service→impl→mapper→SQL→table chain,
    /// summarizing the tables ultimately reached. `search` gives 1 hop and `graph --view focus` is shallow;
    /// `trace` answers "what in the graph does this endpoint actually move".
    Trace(TraceArgs),
    /// Report read/write tables, external effects, transactions, risks and unresolved calls.
    Effects(EffectsArgs),
    /// Find HTTP, scheduled, listener and MQ entrypoints that write a table.
    Writers(WritersArgs),
    /// Generate shell completions for bash / zsh / fish / powershell / elvish.
    Completions(CompletionsArgs),
    /// Diagnose the environment: git, SCIP indexers, Dart, graph.db, config.
    Doctor,
}

#[derive(Debug, clap::Args)]
struct CompletionsArgs {
    /// Shell to generate completions for (bash / zsh / fish / powershell / elvish).
    #[arg(value_enum)]
    shell: clap_complete::Shell,
}

#[derive(Debug, clap::Args)]
struct TraceArgs {
    /// Endpoint / symbol name (matched like `search`), e.g. `selectCraftTree`.
    #[arg(value_parser = non_empty_value)]
    query: String,
    /// Maximum traversal depth (hops); defaults to 12.
    #[arg(long, value_name = "N", default_value_t = 12)]
    depth: usize,
    /// Closure node cap; truncates beyond it, defaults to 400.
    #[arg(long, value_name = "N", default_value_t = 400)]
    max_nodes: usize,
    /// Cap on search hits used as starting points; defaults to 6.
    #[arg(long, value_name = "N", default_value_t = 6)]
    seeds: usize,
    /// Keep framework-noise calls (toString/build...); filtered by default.
    #[arg(long)]
    include_noise: bool,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct EffectsArgs {
    #[arg(value_parser = non_empty_value)]
    query: String,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct WritersArgs {
    #[arg(value_parser = non_empty_value)]
    table: String,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct StatsArgs {
    /// Output JSON.
    #[arg(long)]
    json: bool,
    /// Reset the statistics ledger (deletes `.graphity/stats.jsonl`).
    #[arg(long)]
    reset: bool,
}

#[derive(Debug, clap::Args)]
struct FeaturePackArgs {
    /// Select the scope by file-path prefix (e.g. `lib/alarm`).
    #[arg(long, value_name = "PREFIX")]
    path: Option<String>,
    /// Select the scope by requirement id (reuses the slice to find the files it touches).
    #[arg(long, value_name = "REQ")]
    requirement: Option<String>,
    /// How many "decision evidence" lines to keep per symbol.
    #[arg(long, value_name = "N", default_value_t = 12)]
    max_evidence: usize,
    /// Print a human-readable summary (default prints JSON).
    #[arg(long)]
    text: bool,
}

#[derive(Debug, clap::Args)]
struct SuggestTestsArgs {
    /// Also generate suggestions for type containers.
    #[arg(long)]
    include_types: bool,
    /// Only pure functions (the cheapest, most deterministic cases).
    #[arg(long)]
    only_pure: bool,
    /// Priority threshold; nothing below it is printed (default 1).
    #[arg(long, value_name = "N", default_value_t = 1)]
    min_priority: u32,
    /// Maximum number of symbols to print (0 = unlimited).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max: usize,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct PortCoverageArgs {
    /// Source project's graph.db path (the ported side).
    #[arg(long, value_name = "PATH")]
    source_db: PathBuf,
    /// Target project's graph.db path (the rewriting side).
    #[arg(long, value_name = "PATH")]
    target_db: PathBuf,
    /// Skip type containers; compare callable symbols only.
    #[arg(long)]
    callables_only: bool,
    /// Also list target-only names (absent from the source).
    #[arg(long)]
    include_extra: bool,
    /// Do not filter code-generated files (freezed/.g.dart/l10n etc.; filtered by default).
    #[arg(long)]
    include_generated: bool,
    /// Do not filter test/spec files (filtered by default).
    #[arg(long)]
    include_tests: bool,
    /// Do not filter synthetic/anonymous names (e.g. `<default>` constructors; filtered by default).
    #[arg(long)]
    include_synthetic: bool,
    /// Normalize identifier matching: strip the leading `_` private prefix so Dart `_foo` matches Swift `foo`.
    #[arg(long)]
    normalize_names: bool,
    /// Case-insensitive matching: Java `selectCraftTree` matches Go `SelectCraftTree`
    /// (same for C#/Pascal). Essential for cross-language ports (Java→Go).
    #[arg(long)]
    ignore_case: bool,
    /// Porting map YAML (aliases: source name -> target name); counts renamed ports toward coverage.
    #[arg(long, value_name = "PATH")]
    port_map: Option<PathBuf>,
    /// Extra source/target path globs to exclude (repeatable, e.g. `**/l10n/**`).
    #[arg(long, value_name = "GLOB")]
    exclude: Vec<String>,
    /// Source-side include globs (repeatable): narrows the coverage denominator to one slice of the
    /// source project, e.g. `**/rcmtm-cloud-craft/**` counts only the craft microservice's porting progress. Does not affect the target side.
    #[arg(long = "source-include", value_name = "GLOB")]
    source_include: Vec<String>,
    /// Source-side exclude globs (repeatable), applied after --source-include; only removes entries from
    /// the source-side denominator and never hides target-side extra symbols.
    #[arg(long = "source-exclude", value_name = "GLOB")]
    source_exclude: Vec<String>,
    /// List length cap (0 = unlimited).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max: usize,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct RouteCoverageArgs {
    /// Consumer (client) graph.db path — these routes "must" be implemented by the server.
    #[arg(long, value_name = "PATH")]
    source_db: PathBuf,
    /// Server (rewriting) graph.db path — the routes actually provided.
    #[arg(long, value_name = "PATH")]
    target_db: PathBuf,
    /// Match key takes the last N route segments (0 = full path). Default 2 = controller/action,
    /// tolerant of gateway prefix differences without degenerating into collision-prone bare action names.
    #[arg(long, value_name = "N", default_value_t = graphity_engine::route_coverage::DEFAULT_SUFFIX_SEGMENTS)]
    suffix_segments: usize,
    /// Also list server-only routes (no consumer).
    #[arg(long)]
    include_extra: bool,
    /// Route path globs excluded on both sides (repeatable, e.g. `/token/**`).
    #[arg(long, value_name = "GLOB")]
    exclude: Vec<String>,
    /// List length cap (0 = unlimited).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max: usize,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct GraphEquivArgs {
    /// Source project's graph.db path (ported side, e.g. Java).
    #[arg(long, value_name = "PATH")]
    source_db: PathBuf,
    /// Target project's graph.db path (rewriting side, e.g. Go).
    #[arg(long, value_name = "PATH")]
    target_db: PathBuf,
    /// Source slice path globs (repeatable, e.g. `rcmtm-cloud-craft/**`). Empty = whole graph.
    #[arg(long, value_name = "GLOB")]
    source_scope: Vec<String>,
    /// Target slice path globs (repeatable, e.g. `internal/craft/**`). Empty = whole graph.
    #[arg(long, value_name = "GLOB")]
    target_scope: Vec<String>,
    /// Compare callable symbols only; exclude type containers.
    #[arg(long)]
    callables_only: bool,
    /// Case-insensitive matching: Java `selectCraftTree` matches Go `SelectCraftTree`.
    #[arg(long)]
    ignore_case: bool,
    /// Normalize names: strip non-alphanumerics (aligns snake_case with camelCase).
    #[arg(long)]
    normalize_names: bool,
    /// Do not filter code-generated files (filtered by default).
    #[arg(long)]
    include_generated: bool,
    /// Do not filter test/spec files (filtered by default).
    #[arg(long)]
    include_tests: bool,
    /// Missing/extra list length cap (0 = unlimited).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max: usize,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct IngestArgs {
    /// Workspace slug or id.
    #[arg(long)]
    workspace: String,
    /// Source slug or id (registered in the workspace).
    #[arg(long)]
    source: String,
    /// Registry file (default: $GRAPHITY_HOME or ~/.graphity/registry.sqlite).
    #[arg(long, value_name = "PATH")]
    registry: Option<PathBuf>,
    /// Absolute path of a semantic worker (stdin prompt -> stdout JSON).
    #[arg(long, value_name = "ABS_PATH")]
    semantic_worker: Option<PathBuf>,
    /// Argument passed to the worker (repeatable).
    #[arg(long = "worker-arg")]
    worker_args: Vec<String>,
    /// Model label recorded in provenance and cache keys.
    #[arg(long, default_value = "worker")]
    model: String,
    /// structural | semantic | adaptive (default) | deep.
    #[arg(long, default_value = "adaptive")]
    mode: String,
    /// Model-call budget for this run (deep mode multiplies it); exhaustion
    /// leaves the remaining sections stale for the next run.
    #[arg(long, default_value_t = 100)]
    max_calls: usize,
    /// Semantic worker timeout in seconds (default: 30).
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    worker_timeout: Option<u64>,
    /// Opt in to OCR for PDF pages without a text layer: absolute path of a worker
    /// (stdin JSON request -> stdout JSON `{"text": ...}`). Off by default.
    #[arg(long, value_name = "ABS_PATH")]
    ocr_worker: Option<PathBuf>,
    /// Argument passed to the OCR worker (repeatable).
    #[arg(long = "ocr-worker-arg")]
    ocr_worker_args: Vec<String>,
    /// Declare that the OCR worker sends content off-machine.
    #[arg(long)]
    ocr_external: bool,
    /// Image/audio/video analysis worker (vision and transcription): absolute path
    /// (stdin JSON request -> stdout JSON). Needs --media-consent and a non-structural --mode.
    #[arg(long, value_name = "ABS_PATH")]
    media_worker: Option<PathBuf>,
    /// Argument passed to the media worker (repeatable).
    #[arg(long = "media-worker-arg")]
    media_worker_args: Vec<String>,
    /// Explicit consent to send image/audio/video content to the media worker.
    #[arg(long)]
    media_consent: bool,
    /// Declare that the media worker sends content off-machine.
    #[arg(long)]
    media_external: bool,
    /// Max media files sent to the media worker in one run (rest stay stale).
    #[arg(long, default_value_t = 20)]
    max_media_calls: usize,
    /// Extraction threads (default: GRAPHITY_JOBS or the number of CPUs).
    #[arg(long, default_value_t = 0)]
    jobs: usize,
    /// Declare that the worker sends content off-machine.
    #[arg(long)]
    worker_external: bool,
    /// Allow configured workers (semantic, OCR, media) to open network
    /// connections. Default: the OS sandbox denies socket creation for them.
    #[arg(long)]
    worker_network: bool,
    /// Directory configured workers may write files under (repeatable).
    /// Default: the OS sandbox denies all worker filesystem writes.
    #[arg(long = "worker-write-root", value_name = "DIR")]
    worker_write_roots: Vec<PathBuf>,
    /// Workspace policy: permit external workers (default deny).
    #[arg(long)]
    allow_external: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct WorkspaceArgs { #[command(subcommand)] action: WorkspaceAction }
#[derive(Debug, clap::Subcommand)]
enum WorkspaceAction { Create { slug: String, #[arg(long)] name: Option<String>, #[arg(long)] registry: Option<PathBuf> } }
#[derive(Debug, clap::Args)]
struct ProjectArgs { #[command(subcommand)] action: ProjectAction }
#[derive(Debug, clap::Subcommand)]
enum ProjectAction { Add { #[arg(long)] workspace: String, slug: String, #[arg(long)] name: Option<String>, #[arg(long)] registry: Option<PathBuf> } }
#[derive(Debug, clap::Args)]
struct SourceArgs { #[command(subcommand)] action: SourceAction }
#[derive(Debug, clap::Subcommand)]
enum SourceAction {
    Add { #[arg(long)] workspace: String, #[arg(long)] project: Option<String>, #[arg(long)] name: String, #[arg(long)] path: PathBuf, #[arg(long, default_value = "mixed")] kind: String, #[arg(long)] registry: Option<PathBuf> },
    /// Register a branch/worktree/checkout of an existing source as an isolated revision view (T2.03).
    AddView { #[arg(long)] workspace: String, #[arg(long)] base: String, #[arg(long)] name: String, #[arg(long)] path: PathBuf, #[arg(long)] label: String, #[arg(long)] registry: Option<PathBuf> },
    /// List revision views (optionally of one base source).
    Views { #[arg(long)] workspace: String, #[arg(long)] base: Option<String>, #[arg(long)] registry: Option<PathBuf> },
    /// Record that a view now tracks another branch/revision; re-run `ingest` to reconcile.
    SwitchView { #[arg(long)] workspace: String, #[arg(long)] view: String, #[arg(long)] label: String, #[arg(long)] registry: Option<PathBuf> },
    /// Remove a view and its graph contributions (never touches the files). Requires --yes.
    RemoveView { #[arg(long)] workspace: String, #[arg(long)] view: String, #[arg(long)] yes: bool, #[arg(long)] registry: Option<PathBuf> },
}

#[derive(Debug, clap::Args)]
struct JobsArgs {
    /// List a registry-scoped workspace graph database instead of the
    /// repo-local one.
    #[arg(long)]
    workspace: Option<String>,
    #[arg(long)]
    registry: Option<PathBuf>,
    #[arg(long, default_value_t = 20)]
    limit: usize,
    /// Machine-readable JSON output.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct AuditArgs {
    #[arg(long)]
    registry: Option<PathBuf>,
    #[arg(long, default_value_t = 50)]
    limit: usize,
    /// Machine-readable JSON output.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct BackupArgs {
    #[arg(long)]
    workspace: String,
    #[arg(long)]
    registry: Option<PathBuf>,
    /// T3.03: after the backup, keep only the `N` newest bundles of this
    /// workspace inside the bundle's parent directory. Older bundles are
    /// removed only when they carry a valid manifest for this workspace.
    #[arg(long)]
    retention: Option<usize>,
    /// Encrypt the bundle at rest (manifest v2): the passphrase is read from
    /// this environment variable; only age ciphertext stays on disk. Secrets
    /// are never accepted on argv, where process listings would leak them.
    #[arg(long, value_name = "VAR")]
    passphrase_env: Option<String>,
    destination: PathBuf,
}

#[derive(Debug, clap::Args)]
struct RestoreArgs {
    bundle: PathBuf,
    destination: PathBuf,
    /// Passphrase source for an encrypted bundle (same variable given to
    /// `graphity backup --passphrase-env`). Plain bundles must omit it.
    #[arg(long, value_name = "VAR")]
    passphrase_env: Option<String>,
}

/// Resolve the optional backup passphrase from an environment variable.
fn backup_passphrase(var: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(var) = var else {
        return Ok(None);
    };
    let value = std::env::var(var)
        .map_err(|_| anyhow::anyhow!("environment variable {var} is not set (passphrase source)"))?;
    if value.is_empty() {
        anyhow::bail!("environment variable {var} is empty");
    }
    Ok(Some(value))
}

#[derive(Debug, clap::Args)]
struct QueryArgs {
    /// Check bounded source file hashes before reporting freshness.
    #[arg(long)]
    verify_freshness: bool,
    #[arg(long)]
    workspace: String,
    #[arg(long)]
    project: Option<String>,
    #[arg(long)]
    source: Option<String>,
    #[arg(long, default_value_t = 30)]
    limit: usize,
    #[arg(long, default_value_t = 3)]
    max_depth: usize,
    #[arg(long)]
    cursor: Option<String>,
    #[arg(long)]
    registry: Option<PathBuf>,
    query: String,
}

#[derive(Debug, clap::Args)]
struct SchemaIndexArgs {
    /// Output JSON statistics.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct ContractArgs {
    /// Print only the CREATE TABLE schemas.
    #[arg(long)]
    tables_only: bool,
    /// Print only the serialization key map.
    #[arg(long)]
    keys_only: bool,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct ConstantsArgs {
    /// Also analyze type-container bodies (default analyzes callable symbols only).
    #[arg(long)]
    include_types: bool,
    /// Keep trivial values like 0 / 1 / empty string / bool / char (filtered by default).
    #[arg(long)]
    include_trivial: bool,
    /// Only report values occurring >= N times (default 1).
    #[arg(long, value_name = "N", default_value_t = 1)]
    min_occurrences: usize,
    /// Only one literal kind: `int` / `float` / `str` / `bool` / `char`.
    #[arg(long, value_name = "KIND")]
    kind: Option<String>,
    /// Maximum number of deduplicated values to print (0 = unlimited).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max: usize,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct FactsArgs {
    /// Also analyze type-container (class / struct / enum) bodies; default analyzes callable symbols only.
    #[arg(long)]
    include_types: bool,
    /// Only print symbols of this purity: `pure` / `impure` / `unknown`.
    #[arg(long, value_name = "PURITY")]
    purity: Option<String>,
    /// Maximum number of symbols to print (0 = unlimited).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max: usize,
    /// How many evidence lines to show per symbol.
    #[arg(long, value_name = "N", default_value_t = 20)]
    max_evidence: usize,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct PurityArgs {
    /// Also analyze type-container (class / struct / enum) bodies.
    #[arg(long)]
    include_types: bool,
    /// Only list this purity: `pure` / `impure` / `unknown`.
    #[arg(long, value_name = "PURITY")]
    only: Option<String>,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct GraphDiffArgs {
    /// Base graph database path.
    #[arg(long, value_name = "PATH")]
    base_db: std::path::PathBuf,
    /// Head graph database path.
    #[arg(long, value_name = "PATH")]
    head_db: std::path::PathBuf,
    /// Optional: base repository root. When provided together with `--head-root`, graph-diff
    /// additionally reads both sides' `.graphity/candidates/business_logic.yaml`
    /// and reports business candidates added / removed / status-changed.
    #[arg(long = "base-root", value_name = "PATH")]
    base_repo_root: Option<std::path::PathBuf>,
    /// Optional: head repository root. See `--base-root`.
    #[arg(long = "head-root", value_name = "PATH")]
    head_repo_root: Option<std::path::PathBuf>,
    /// Output format: `text`, `json`.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    format: TextJsonFormatArg,
}

#[derive(Debug, clap::Args)]
struct QuestionsArgs {
    /// Maximum questions per category (default 20).
    #[arg(long, value_name = "N", default_value_t = 20)]
    max_per_category: usize,
    /// Output format: `text`, `json`.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    format: TextJsonFormatArg,
}

#[derive(Debug, clap::Args)]
struct DashboardArgs {
    /// Output file path (default `.graphity/export/dashboard.html`; required with `--workspace`).
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    /// Build the dashboard from a workspace graph (slug or id) instead of the repo index.
    #[arg(long)]
    workspace: Option<String>,
    /// With `--workspace`: restrict to one registered source (slug or id).
    #[arg(long, requires = "workspace")]
    source: Option<String>,
    /// Registry file (default: $GRAPHITY_HOME or ~/.graphity/registry.sqlite).
    #[arg(long, value_name = "PATH")]
    registry: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
struct FeaturesArgs {
    /// Maximum number of clusters printed. 0 = adapt to repo size (~1 cluster per 250 symbols, 20–80).
    #[arg(long, value_name = "N", default_value_t = 0)]
    max_clusters: usize,
    /// Maximum BFS depth for label propagation (default 3).
    #[arg(long, value_name = "N", default_value_t = 3)]
    max_depth: usize,
    /// Minimum nodes per cluster; smaller clusters are not reported (default 3).
    #[arg(long, value_name = "N", default_value_t = 3)]
    min_cluster_size: usize,
    /// Output format: `text`, `json`.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    format: TextJsonFormatArg,
}

#[derive(Debug, clap::Args)]
struct SelectTestsArgs {
    /// Base branch / commit (default `origin/main`; unified with `impact`).
    // Unified with `impact` so switching between the two git-diff analyses is
    // not a trap on a fresh clone (#112).
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// Head branch / commit (default HEAD).
    #[arg(long, default_value = "HEAD")]
    head: String,
    /// Compare `--base` against the current working tree instead of the committed head, so
    /// `select-tests` also runs on uncommitted changes (aligned with `impact --worktree`
    /// to avoid a trap when switching between the two git-diff analyses). Ignores `--head` when set.
    #[arg(long)]
    worktree: bool,
    /// Let the algorithm walk a few extra steps along reverse `Calls` / `References` edges,
    /// pulling indirectly depended-on tests into the candidates. Off by default because
    /// signal completeness depends on the code graph's own quality.
    #[arg(long)]
    include_deps: bool,
    /// Maximum reverse-BFS depth in `--include-deps` mode (default 2).
    #[arg(long, value_name = "N", default_value_t = 2)]
    max_depth: usize,
    /// Output format: `text`, `json`.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    format: TextJsonFormatArg,
}

#[derive(Debug, clap::Args)]
struct SimilarArgs {
    /// Only return similar clusters containing this symbol id.
    #[arg(long, value_name = "SYMBOL_ID")]
    node: Option<String>,
    /// Minimum normalized token count per function body; smaller bodies are ignored (default 12).
    #[arg(long, value_name = "N", default_value_t = graphity_engine::similarity::DEFAULT_MIN_TOKENS)]
    min_tokens: usize,
    /// Minimum members per cluster (default 2; any duplication is reported).
    #[arg(long, value_name = "N", default_value_t = 2)]
    min_cluster_size: usize,
    /// Detection tiers: `exact` structural fingerprint only, `near` SimHash only, `all` both (default).
    #[arg(long, value_name = "MODE", default_value = "all")]
    mode: SimilarModeArg,
    /// Minimum SimHash similarity for near clusters (only in `near` / `all` modes; default 0.85).
    #[arg(long, value_name = "FLOAT", default_value_t = graphity_engine::similarity::DEFAULT_MIN_SIMILARITY)]
    min_score: f32,
    /// SimHash shingle width (default 5).
    #[arg(long, value_name = "K", default_value_t = graphity_engine::similarity::DEFAULT_SHINGLE_K)]
    shingle_k: usize,
    /// Maximum symbol count entering the O(N²) pairwise comparison; beyond it the near tier is skipped and flagged in stats. Default 20000.
    #[arg(long, value_name = "N", default_value_t = graphity_engine::similarity::DEFAULT_MAX_PAIRWISE_SYMBOLS)]
    max_pairwise: usize,
    /// Output format: `text`, `json`.
    #[arg(long, value_name = "FORMAT", default_value = "text")]
    format: TextJsonFormatArg,
}

#[derive(Debug, clap::Args)]
struct DeadCodeArgs {
    /// Minimum confidence filter: `high` / `medium` / `low`. Default `medium`.
    #[arg(long, value_enum, default_value_t = DeadCodeConfidenceArg::Medium)]
    min_confidence: DeadCodeConfidenceArg,
    /// Also analyze orphan test nodes (by default tests are not reported as dead; they serve as entry points).
    #[arg(long)]
    include_tests: bool,
    /// Output JSON (default prints human-readable text).
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum DeadCodeConfidenceArg {
    High,
    Medium,
    Low,
}

impl DeadCodeConfidenceArg {
    fn into_engine(self) -> graphity_engine::dead_code::DeadCodeConfidence {
        use graphity_engine::dead_code::DeadCodeConfidence;
        match self {
            DeadCodeConfidenceArg::High => DeadCodeConfidence::High,
            DeadCodeConfidenceArg::Medium => DeadCodeConfidence::Medium,
            DeadCodeConfidenceArg::Low => DeadCodeConfidence::Low,
        }
    }
}

#[derive(Debug, clap::Args)]
struct GraphArgs {
    /// Output format.
    #[arg(long, value_enum, default_value_t = GraphFormatArg::Html)]
    format: GraphFormatArg,
    /// Default visible surface: overview (modules), code (modules+drilldown),
    /// business (REQ subgraph) or focus (focus + 1-hop neighbourhood).
    #[arg(long, value_enum, default_value_t = GraphViewArg::Overview)]
    view: GraphViewArg,
    /// Where to write the rendered output. Defaults to stdout for JSON and
    /// Mermaid, and to `.graphity/export/graph.html` for HTML.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Focus on a single business id (`REQ-…`), module path or full
    /// artifact id.
    #[arg(long)]
    focus: Option<String>,
    /// Hide check/risk findings from the export. Defaults to true (include).
    #[arg(long, default_value_t = true)]
    include_risks: bool,
    /// T3.05 — annotate nodes with evidence counts (opt-in).
    #[arg(long)]
    include_evidence: bool,
    /// Overlay the `.graphity/candidates/business_logic.yaml` candidates
    /// (and any human-accepted candidates promoted into the confirmed
    /// graph) on top of the structural view. Defaults to true so the
    /// confirmed loop is visible by default; pass `--include-candidates=false`
    /// to hide the AI overlay.
    #[arg(
        long,
        default_value_t = true,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        default_missing_value = "true"
    )]
    include_candidates: bool,
    /// Cap the number of nodes; emits a `graph_truncated` finding when hit.
    #[arg(long)]
    max_nodes: Option<usize>,
    /// Pretty-print the JSON output.
    #[arg(long)]
    pretty: bool,
    /// Show framework-noise edges (toString / dispose / initState / build /
    /// hashCode / …). Off by default; on means "give me the full noisy graph".
    #[arg(long, default_value_t = false)]
    include_noise: bool,
}

/// Shared `--format text|json` ValueEnum (#115) for features / graph-diff /
/// questions / select-tests / similar — replaces five bare-`String` fields
/// whose only difference was the file they lived in. An invalid value is now
/// rejected at parse time (exit 2) instead of by a per-command runtime bail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum TextJsonFormatArg {
    /// Human-readable text (default).
    Text,
    /// JSON for agents / scripts.
    Json,
}

impl From<TextJsonFormatArg> for commands::output::TextJsonFormat {
    fn from(value: TextJsonFormatArg) -> Self {
        match value {
            TextJsonFormatArg::Text => commands::output::TextJsonFormat::Text,
            TextJsonFormatArg::Json => commands::output::TextJsonFormat::Json,
        }
    }
}

/// `graphity similar --mode` ValueEnum (#115).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum SimilarModeArg {
    /// Tier 1 only: structural fingerprint (exact AST).
    Exact,
    /// Tier 2 only: SimHash near-duplicates.
    Near,
    /// Both tiers (default).
    All,
}

impl From<SimilarModeArg> for graphity_engine::similarity::SimilarityMode {
    fn from(value: SimilarModeArg) -> Self {
        match value {
            SimilarModeArg::Exact => graphity_engine::similarity::SimilarityMode::Exact,
            SimilarModeArg::Near => graphity_engine::similarity::SimilarityMode::Near,
            SimilarModeArg::All => graphity_engine::similarity::SimilarityMode::All,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum GraphFormatArg {
    Json,
    Html,
    Mermaid,
    /// Static, script-free SVG image (T3.05).
    Svg,
    /// Self-contained WebGL force-directed "constellation" view of the full
    /// graph topology (the `webui` viewer with the data baked in).
    Web,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum GraphViewArg {
    Overview,
    Code,
    Business,
    Focus,
}

impl From<GraphFormatArg> for commands::graph::GraphFormat {
    fn from(value: GraphFormatArg) -> Self {
        match value {
            GraphFormatArg::Json => commands::graph::GraphFormat::Json,
            GraphFormatArg::Html => commands::graph::GraphFormat::Html,
            GraphFormatArg::Mermaid => commands::graph::GraphFormat::Mermaid,
            GraphFormatArg::Web => commands::graph::GraphFormat::Web,
            GraphFormatArg::Svg => commands::graph::GraphFormat::Svg,
        }
    }
}

impl From<GraphViewArg> for graphity_engine::graph::GraphView {
    fn from(value: GraphViewArg) -> Self {
        match value {
            GraphViewArg::Overview => graphity_engine::graph::GraphView::Overview,
            GraphViewArg::Code => graphity_engine::graph::GraphView::Code,
            GraphViewArg::Business => graphity_engine::graph::GraphView::Business,
            GraphViewArg::Focus => graphity_engine::graph::GraphView::Focus,
        }
    }
}

#[derive(Debug, clap::Args)]
struct CandidateArgs {
    #[command(subcommand)]
    sub: CandidateSub,
}

#[derive(Debug, Subcommand)]
enum CandidateSub {
    /// List all pending (or all) business candidates.
    List(CandidateListArgs),
    /// Show one candidate's full business description, evidence and risks.
    Show(CandidateShowArgs),
    /// Write the review verdict back to `.graphity/candidates/business_logic.yaml`.
    Review(CandidateReviewArgs),
}

#[derive(Debug, clap::Args)]
struct CandidateListArgs {
    /// Include accepted / rejected candidates.
    #[arg(long)]
    all: bool,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct CandidateShowArgs {
    /// Candidate id.
    #[arg(value_parser = non_empty_value)]
    id: String,
    /// Output JSON. Equivalent to `--format json`; conflicts with an explicit `--format`.
    #[arg(long, conflicts_with = "format")]
    json: bool,
    /// P14 — output format. `mermaid` renders a partial flowchart of
    /// "business description -> evidence files/symbols/tests"; statuses map to
    /// accepted (Confirmed) or candidate (Candidate) shapes.
    #[arg(long, value_enum, default_value_t = CandidateShowFormatArg::Text)]
    format: CandidateShowFormatArg,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CandidateShowFormatArg {
    Text,
    Json,
    Mermaid,
}

impl CandidateShowFormatArg {
    fn into_command_format(self) -> commands::candidate::CandidateShowFormat {
        match self {
            CandidateShowFormatArg::Text => commands::candidate::CandidateShowFormat::Text,
            CandidateShowFormatArg::Json => commands::candidate::CandidateShowFormat::Json,
            CandidateShowFormatArg::Mermaid => commands::candidate::CandidateShowFormat::Mermaid,
        }
    }
}

#[derive(Debug, clap::Args)]
struct CandidateReviewArgs {
    /// Candidate id.
    #[arg(value_parser = non_empty_value)]
    id: String,
    /// Accept (accepted).
    #[arg(long, group = "verdict")]
    accept: bool,
    /// Reject (rejected).
    #[arg(long, group = "verdict")]
    reject: bool,
    /// Needs changes (needs_changes).
    #[arg(long = "needs-changes", group = "verdict")]
    needs_changes: bool,
    /// Pending (pending).
    #[arg(long, group = "verdict")]
    pending: bool,
    /// Reviewer (defaults to $USER).
    #[arg(long)]
    reviewer: Option<String>,
    /// Review note.
    #[arg(long)]
    note: Option<String>,
    /// Text of an open question to mark as "answered"; repeatable to accumulate.
    #[arg(long = "answer")]
    answers: Vec<String>,
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct LogicArgs {
    /// Output JSON.
    #[arg(long)]
    json: bool,
    /// Only list entries with risks (anything that is not confirmed_link).
    #[arg(long)]
    only_risks: bool,
}

#[derive(Debug, clap::Args)]
struct ProposeArgs {
    /// Output format: `json` (default; evidence pack to feed an AI) / `markdown` (readable business-
    /// document draft with embedded prompts) / `text` (quick human overview).
    #[arg(long, value_enum, default_value_t = ProposeFormatArg::Json)]
    format: ProposeFormatArg,
    /// Write to a file instead of stdout (e.g. `.graphity/export/business-pack.md`).
    #[arg(long)]
    out: Option<PathBuf>,
    /// Pretty-print the `--format json` output.
    #[arg(long)]
    pretty: bool,
    /// Maximum business modules reported (by signal score, descending; default 40).
    #[arg(long, value_name = "N", default_value_t = 40)]
    max_modules: usize,
    /// Maximum entry-point symbols listed per module (default 8).
    #[arg(long, value_name = "N", default_value_t = 8)]
    max_entry_points: usize,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ProposeFormatArg {
    Json,
    Markdown,
    Text,
}

impl ProposeFormatArg {
    fn into_command_format(self) -> commands::propose::ProposeFormat {
        match self {
            ProposeFormatArg::Json => commands::propose::ProposeFormat::Json,
            ProposeFormatArg::Markdown => commands::propose::ProposeFormat::Markdown,
            ProposeFormatArg::Text => commands::propose::ProposeFormat::Text,
        }
    }
}

#[derive(Debug, clap::Args)]
struct BusinessDocArgs {
    /// Output format: `markdown` (default; readable business document) / `json` (structured) /
    /// `text` (quick overview).
    #[arg(long, value_enum, default_value = "markdown")]
    format: BusinessDocFormatArg,
    /// Write to a file instead of stdout (e.g. `.graphity/export/business-doc.md`).
    #[arg(long)]
    out: Option<PathBuf>,
    /// Also include not-yet-confirmed candidates (proposed / pending / needs_changes),
    /// marked as drafts in the document. Useful to preview while the review is incomplete.
    #[arg(long)]
    include_proposed: bool,
    /// Also include rejected candidates (excluded by default).
    #[arg(long)]
    include_rejected: bool,
    /// Pretty-print the `--format json` output.
    #[arg(long)]
    pretty: bool,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum BusinessDocFormatArg {
    Markdown,
    Json,
    Text,
}

impl BusinessDocFormatArg {
    fn into_command_format(self) -> commands::business_doc::BusinessDocFormat {
        match self {
            BusinessDocFormatArg::Markdown => commands::business_doc::BusinessDocFormat::Markdown,
            BusinessDocFormatArg::Json => commands::business_doc::BusinessDocFormat::Json,
            BusinessDocFormatArg::Text => commands::business_doc::BusinessDocFormat::Text,
        }
    }
}

#[derive(Debug, clap::Args)]
struct SearchArgs {
    /// Free-text query (keywords). Mutually exclusive with `--code` / `--file`.
    query: Option<String>,
    /// Code-snippet input: deterministically extracts identifiers / strings / path segments
    /// as keywords (the CLI does no AI query expansion).
    #[arg(long)]
    code: Option<String>,
    /// Exact-location entry: file path (combine with `--line`).
    #[arg(long)]
    file: Option<String>,
    /// Exact-location entry: line number.
    #[arg(long)]
    line: Option<u32>,
    /// Subgraph expansion depth (default 1). 0 returns only the hit nodes.
    #[arg(long, default_value_t = 1)]
    depth: usize,
    /// Cap on direct hits (does not limit 1-hop neighbours).
    #[arg(long, default_value_t = 25)]
    limit: usize,
    /// Filter hits by node kind. Repeatable or comma-separated:
    /// `--kind method,class,test`. Accepts aliases
    /// such as `dart_method` / `method`.
    #[arg(long, value_delimiter = ',')]
    kind: Vec<String>,
    /// Output format: `text` (default) / `json` / `html` / `mermaid`.
    /// - `html` renders a search-driven single-file reader;
    /// - `mermaid` prints a `flowchart LR` subgraph suitable for PRs / design docs.
    #[arg(long, value_enum, default_value_t = SearchFormatArg::Text)]
    format: SearchFormatArg,
    /// Back-compat alias — equivalent to `--format json`; conflicts with an explicit `--format`.
    #[arg(long, conflicts_with = "format")]
    json: bool,
    /// Default write path for `--format html` is
    /// `<repo_root>/.graphity/export/search-<slug>.html`; with
    /// `--format mermaid` the output goes to the given path (printed to stdout by default).
    /// An explicit path is exempt from the `.graphity/` non-invasiveness rule — the user
    /// chose that output location; without the flag Graphity only ever writes into `.graphity/`.
    // `--out` is the canonical name across all commands (#91); `--output`
    // stays a hidden back-compat alias for existing scripts.
    #[arg(long = "out", alias = "output", value_name = "FILE")]
    output: Option<PathBuf>,
    /// Keep framework-noise calls (toString / build / dispose / ...).
    /// Filtered by default.
    #[arg(long)]
    include_noise: bool,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum SearchFormatArg {
    Text,
    Json,
    Html,
    /// P14 — emit a Mermaid `flowchart LR` of the search subgraph,
    /// suitable for embedding in PR descriptions or design docs.
    Mermaid,
}

impl SearchFormatArg {
    fn into_command_format(self) -> commands::search::SearchFormat {
        match self {
            SearchFormatArg::Text => commands::search::SearchFormat::Text,
            SearchFormatArg::Json => commands::search::SearchFormat::Json,
            SearchFormatArg::Html => commands::search::SearchFormat::Html,
            SearchFormatArg::Mermaid => commands::search::SearchFormat::Mermaid,
        }
    }
}

#[derive(Debug, clap::Args)]
struct ConnectArgs {
    #[command(subcommand)]
    sub: ConnectSub,
}

#[derive(Debug, Subcommand)]
enum ConnectSub {
    /// Emit an evidence pack (JSON) describing requirements, orphan symbols
    /// and orphan tests. Pipe this to an AI to generate candidate links.
    Propose(ConnectProposeArgs),
    /// Validate AI-generated candidates and merge accepted ones into
    /// `.graphity/links.yaml`.
    Apply(ConnectApplyArgs),
}

#[derive(Debug, clap::Args)]
struct ConnectProposeArgs {
    /// Write the evidence pack to a file instead of stdout.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Pretty-print the JSON output.
    #[arg(long)]
    pretty: bool,
}

#[derive(Debug, clap::Args)]
struct ConnectApplyArgs {
    /// Path to the AI-generated candidates YAML.
    #[arg(long)]
    candidates: PathBuf,
    /// Validate only — do not modify `.graphity/links.yaml`.
    #[arg(long)]
    dry_run: bool,
    /// Emit a machine-readable JSON outcome.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct CheckArgs {
    /// Output a machine-readable JSON document.
    #[arg(long)]
    json: bool,
    /// Exit with code 1 even when only warnings are reported.
    #[arg(long)]
    fail_on_warning: bool,
}

#[derive(Debug, clap::Args)]
struct ContextArgs {
    /// The requirement ID (e.g. `REQ-WATERMARK-001`).
    #[arg(value_parser = non_empty_value)]
    requirement: String,
    /// Skip inlining doc/code/test source snippets.
    #[arg(long)]
    no_snippets: bool,
    /// Output a machine-readable JSON document.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct ImpactArgs {
    /// Base git ref to diff against (default: `origin/main`).
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// Head git ref (default: `HEAD`).
    #[arg(long, default_value = "HEAD")]
    head: String,
    /// Diff `--base` against the current working tree instead of a committed
    /// head, so `impact` can run on uncommitted changes without a throwaway
    /// commit. `--head` is ignored when set. Tracked (staged/unstaged) edits
    /// are included; brand-new untracked files are not (git diff semantics).
    #[arg(long)]
    worktree: bool,
    /// Output a machine-readable JSON document. Equivalent to
    /// `--format json` and kept for back-compat; conflicts with an
    /// explicit `--format`.
    #[arg(long, conflicts_with = "format")]
    json: bool,
    /// Output format: `text` (default) / `json` / `mermaid`. `mermaid`
    /// renders a partial `flowchart LR` of "changed files -> impacted business -> suggested tests";
    /// edges come from `ImpactReport.impact_edges` (real graph edges),
    /// not synthesized approximations.
    #[arg(long, value_enum, default_value_t = ImpactFormatArg::Text)]
    format: ImpactFormatArg,
    /// Output file path for `--format mermaid`; printed to stdout when omitted.
    // `--out` is the canonical name across all commands (#91); `--output`
    // stays a hidden back-compat alias for existing scripts.
    #[arg(long = "out", alias = "output", value_name = "FILE")]
    output: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ImpactFormatArg {
    Text,
    Json,
    Mermaid,
}

impl ImpactFormatArg {
    fn into_command_format(self) -> commands::impact::ImpactFormat {
        match self {
            ImpactFormatArg::Text => commands::impact::ImpactFormat::Text,
            ImpactFormatArg::Json => commands::impact::ImpactFormat::Json,
            ImpactFormatArg::Mermaid => commands::impact::ImpactFormat::Mermaid,
        }
    }
}

#[derive(Debug, clap::Args)]
struct SliceArgs {
    /// The requirement ID (e.g. `REQ-WATERMARK-001`).
    #[arg(value_parser = non_empty_value)]
    requirement: String,
    /// Output a machine-readable JSON document instead of human text.
    #[arg(long)]
    json: bool,
    /// P14 — how many hops to follow `Calls` / `References` from each
    /// declared implementation symbol. `0` recovers the manifest-only
    /// slice.
    #[arg(long, default_value_t = 1)]
    call_depth: usize,
}

#[derive(Debug, clap::Args)]
struct IndexArgs {
    /// Only index documentation (Markdown). Useful before any code adapter is ready.
    #[arg(long)]
    docs_only: bool,
    /// Exit non-zero (2) when an indexer partially failed (parse timeout, SCIP
    /// failure, schema skip). Default true; pass `--fail-on-partial=false` to
    /// tolerate partial failures and exit 0 (#232).
    #[arg(
        long,
        action = clap::ArgAction::Set,
        default_value_t = true,
        num_args = 0..=1,
        default_missing_value = "true"
    )]
    fail_on_partial: bool,
}

#[derive(Debug, clap::Args)]
struct UninstallArgs {
    /// Versioned install root (default: $GRAPHITY_INSTALL_DIR or ~/.local/opt/graphity).
    #[arg(long)]
    install_dir: Option<std::path::PathBuf>,
    /// Directory holding the `graphity` / `graphity-mcp` links (default:
    /// $GRAPHITY_BIN_DIR or ~/.local/bin).
    #[arg(long)]
    bin_dir: Option<std::path::PathBuf>,
    /// Actually remove the files; without it the command only prints the plan.
    #[arg(long)]
    yes: bool,
}

#[derive(Debug, clap::Args)]
struct InstallArgs {
    /// Install the bundled Graphity skill for the selected agents.
    #[arg(long)]
    skill: bool,
    /// Agent target(s) to configure. Repeat or use comma-separated values.
    #[arg(
        long = "agent",
        value_enum,
        value_delimiter = ','
    )]
    agents: Option<Vec<InstallAgentArg>>,
    /// Config location. Local is project scoped; global writes under HOME.
    #[arg(long, value_enum, default_value_t = InstallLocationArg::Local)]
    location: InstallLocationArg,
    /// Print the planned writes without touching files.
    #[arg(long)]
    dry_run: bool,
    /// Add Claude Code auto-allow permissions for Graphity MCP tools.
    #[arg(long)]
    auto_allow: bool,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum InstallAgentArg {
    Agents,
    Cursor,
    Claude,
    Codex,
    Kilo,
    Opencode,
}

impl From<InstallAgentArg> for commands::install::AgentTarget {
    fn from(value: InstallAgentArg) -> Self {
        match value {
            InstallAgentArg::Agents => commands::install::AgentTarget::Agents,
            InstallAgentArg::Cursor => commands::install::AgentTarget::Cursor,
            InstallAgentArg::Claude => commands::install::AgentTarget::Claude,
            InstallAgentArg::Codex => commands::install::AgentTarget::Codex,
            InstallAgentArg::Kilo => commands::install::AgentTarget::Kilo,
            InstallAgentArg::Opencode => commands::install::AgentTarget::Opencode,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum InstallLocationArg {
    Local,
    Global,
}

impl From<InstallLocationArg> for commands::install::InstallLocation {
    fn from(value: InstallLocationArg) -> Self {
        match value {
            InstallLocationArg::Local => commands::install::InstallLocation::Local,
            InstallLocationArg::Global => commands::install::InstallLocation::Global,
        }
    }
}

#[derive(Debug, clap::Args)]
struct WatchArgs {
    /// Only index documentation when the watcher triggers.
    #[arg(long)]
    docs_only: bool,
    /// Do not run an initial `graphity index` before entering watch mode.
    #[arg(long)]
    no_initial_index: bool,
    /// Collect one snapshot and exit. Useful for CI smoke tests.
    #[arg(long)]
    once: bool,
    /// Poll interval in milliseconds.
    #[arg(long, value_name = "MS", default_value_t = 2000)]
    interval_ms: u64,
    /// Debounce delay after a detected change before re-indexing.
    #[arg(long, value_name = "MS", default_value_t = 500)]
    debounce_ms: u64,
}

#[derive(Debug, clap::Args)]
struct ExportArgs {
    /// Output format. MVP-0 only supports `jsonl`.
    #[arg(long, value_enum, default_value_t = ExportFormatArg::Jsonl)]
    format: ExportFormatArg,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ExportFormatArg {
    Jsonl,
}

impl From<ExportFormatArg> for graphity_engine::ExportFormat {
    fn from(value: ExportFormatArg) -> Self {
        match value {
            ExportFormatArg::Jsonl => graphity_engine::ExportFormat::Jsonl,
        }
    }
}

/// clap `value_parser` that rejects an empty / whitespace-only positional
/// argument (#114). An empty id or query is never meaningful and otherwise
/// reaches the engine as a silent zero-hit query (or a downstream unwrap); a
/// usage error at parse time is the honest, scriptable response.
fn non_empty_value(s: &str) -> Result<String, String> {
    if s.trim().is_empty() {
        Err("value must not be empty".to_string())
    } else {
        Ok(s.to_string())
    }
}

fn main() -> ExitCode {
    reset_sigpipe();
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            // T3.02 — the error chain may quote engine/provider output, so it
            // passes through secret redaction before it reaches stderr.
            let redacted = graphity_engine::redact::redact(&format!("{err:#}"));
            eprintln!("graphity: {}", redacted.text);
            // #233 — one place maps a runner error to its exit code: explicit
            // `UserError` or an engine `UserInput`/`NotFound` (anywhere in the
            // cause chain) → 2; everything else → 70 (internal). Replaces the
            // legacy undifferentiated exit 1 so CI can tell "you wrote the
            // invocation wrong" from "something broke".
            ExitCode::from(exit_code::classify(&err))
        }
    }
}

/// Restore the default `SIGPIPE` disposition so piping output into `head`,
/// `less`, etc. terminates the process quietly instead of panicking on the
/// next broken-pipe `stdout` write. Rust installs `SIG_IGN` for `SIGPIPE` at
/// startup, which turns a closed reader into an `ErrorKind::BrokenPipe` panic
/// deep inside `println!` (observed as a confusing exit code 101). A search /
/// report tool that advertises itself as a `grep` replacement must compose
/// cleanly in shell pipelines, so we opt back into the conventional behaviour.
/// The `sigpipe` crate encapsulates the platform `unsafe`, keeping this crate
/// within the workspace `unsafe_code = "forbid"` policy; it is a no-op on
/// non-Unix targets.
fn reset_sigpipe() {
    sigpipe::reset();
}

/// Top-level `--help` epilogue: command category index (#128), exit-code
/// contract (#233), and the environment-variable listing (#234). The
/// environment section is generated from [`env::REGISTRY`] at runtime so the
/// registry is the single source of truth for both `--help` and
/// `docs/environment.md`.
fn after_help_text() -> String {
    let mut s = String::from(
        "Primary binary: graphity.\n\nCommands by category (#128):\n  Setup     init, install, index, watch, doctor, completions\n  Query     search, trace, effects, writers, slice, context, impact, select-tests, questions, check\n  Graph     graph, graph-diff, graph-equiv, export, dashboard\n  Analysis dead-code, similar, features, facts, purity, constants, contract, suggest-tests\n  Business  candidate, logic, propose, business-doc, connect\n  Migration port-coverage, route-coverage, schema-index, feature-pack\n  Telemetry stats\n\nExit codes (#233): 0 success · 2 user error (bad argument, no workspace/file, partial index, doctor/ check findings) · 70 internal failure. See docs/cli-exit-codes.md.",
    );
    s.push_str("\n\n");
    s.push_str(&env::render_environment_help());
    s
}

fn run() -> Result<u8> {
    // #234 — append the Environment section (generated from env::REGISTRY) to
    // the top-level --help, then parse. The builder overrides the derive
    // attribute because the registry is only resolvable at runtime.
    use clap::{CommandFactory, FromArgMatches};
    let matches = Cli::command()
        .after_help(after_help_text())
        .get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    // #127 — install the tracing subscriber before any runner can emit
    // events. Engine/store libraries only emit; the CLI owns the sink.
    logging::init_logging(cli.verbose, cli.quiet);
    let cmd_name = command_name(&cli.command);
    let repo_root = cli.repo_root.clone();
    let start = std::time::Instant::now();
    let outcome: Result<u8> = dispatch(cli);
    let duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let ok = matches!(&outcome, Ok(0));
    let metrics = graphity_engine::stats::take_metrics();
    let stat = graphity_engine::stats::make_stat(cmd_name, duration_ms, ok, metrics);
    if !matches!(cmd_name, "workspace" | "project" | "source" | "ingest" | "query" | "backup" | "restore") {
    match graphity_engine::config::workspace_dir_for_repo(&repo_root) {
        Ok(stats_dir) => {
            if let Err(error) = graphity_engine::stats::append_stat(&stats_dir, &stat) {
                tracing::warn!("command statistics not recorded: {error}");
            }
        }
        Err(error) => tracing::warn!("command statistics skipped: {error}"),
    }
    }
    outcome
}

fn open_onboarding_registry(path: Option<PathBuf>) -> Result<graphity_store::registry::Registry> {
    let path = match path { Some(path) => path, None => commands::ingest::default_registry()? };
    let parent = path.parent().ok_or_else(|| exit_code::UserError("registry needs a parent directory".into()))?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
    builder.create(parent)?;
    if std::fs::symlink_metadata(parent)?.file_type().is_symlink() {
        return Err(exit_code::UserError("registry directory must not be a symlink".into()).into());
    }
    if let Ok(metadata) = std::fs::symlink_metadata(&path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(exit_code::UserError("registry path must be a regular file".into()).into());
        }
    }
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(parent)?.permissions().mode() & 0o077 != 0 {
            return Err(exit_code::UserError("registry directory must be owner-only (mode 0700)".into()).into());
        }
    }
    let registry = graphity_store::registry::Registry::open(&path)?;
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(registry)
}

/// Clamp a runner's `i32` exit code into the `u8` the process returns. Negative
/// or oversized codes (none are expected — they are 0/1/2) collapse to 1.
fn exit_code(exit: i32) -> u8 {
    u8::try_from(exit).unwrap_or(1)
}

/// Stable kebab-case name for a command, used as the stats ledger key.
fn command_name(command: &Commands) -> &'static str {
    match command {
        Commands::Init => "init",
        Commands::Install(_) => "install",
        Commands::Uninstall(_) => "uninstall",
        Commands::Index(_) => "index",
        Commands::Watch(_) => "watch",
        Commands::Slice(_) => "slice",
        Commands::Impact(_) => "impact",
        Commands::Check(_) => "check",
        Commands::Context(_) => "context",
        Commands::Connect(args) => match &args.sub {
            ConnectSub::Propose(_) => "connect-propose",
            ConnectSub::Apply(_) => "connect-apply",
        },
        Commands::Export(_) => "export",
        Commands::Graph(_) => "graph",
        Commands::Candidate(args) => match &args.sub {
            CandidateSub::List(_) => "candidate-list",
            CandidateSub::Show(_) => "candidate-show",
            CandidateSub::Review(_) => "candidate-review",
        },
        Commands::Logic(_) => "logic",
        Commands::Propose(_) => "propose",
        Commands::BusinessDoc(_) => "business-doc",
        Commands::Search(_) => "search",
        Commands::DeadCode(_) => "dead-code",
        Commands::Similar(_) => "similar",
        Commands::SelectTests(_) => "select-tests",
        Commands::Features(_) => "features",
        Commands::GraphDiff(_) => "graph-diff",
        Commands::Questions(_) => "questions",
        Commands::Dashboard(_) => "dashboard",
        Commands::Facts(_) => "facts",
        Commands::Purity(_) => "purity",
        Commands::Constants(_) => "constants",
        Commands::Contract(_) => "contract",
        Commands::PortCoverage(_) => "port-coverage",
        Commands::RouteCoverage(_) => "route-coverage",
        Commands::GraphEquiv(_) => "graph-equiv",
        Commands::SchemaIndex(_) => "schema-index",
        Commands::Ingest(_) => "ingest",
        Commands::Query(_) => "query",
        Commands::Workspace(_) => "workspace",
        Commands::Project(_) => "project",
        Commands::Source(_) => "source",
        Commands::Backup(_) => "backup",
        Commands::Snapshot(_) => "snapshot",
        Commands::Intel(_) => "intel",
        Commands::Events(_) => "events",
        Commands::VerifyPlan(_) => "verify-plan",
        Commands::Onboard(_) => "onboard",
        Commands::Release(_) => "release",
        Commands::Restore(_) => "restore",
        Commands::SuggestTests(_) => "suggest-tests",
        Commands::FeaturePack(_) => "feature-pack",
        Commands::Stats(_) => "stats",
        Commands::Jobs(_) => "jobs",
        Commands::Audit(_) => "audit",
        Commands::Trace(_) => "trace",
        Commands::Effects(_) => "effects",
        Commands::Writers(_) => "writers",
        Commands::Completions(_) => "completions",
        Commands::Doctor => "doctor",
    }
}

/// Dispatch a parsed command to its runner, returning the process exit code.
/// Takes the whole `Cli` by value: the match consumes `cli.command` while the
/// arms read the disjoint `cli.repo_root` field (allowed within one function).
fn dispatch(cli: Cli) -> Result<u8> {
    match cli.command {
        Commands::Init => commands::init::run(&cli.repo_root).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Install(args) => commands::install::run(
            &cli.repo_root,
            commands::install::InstallRunArgs {
                skill: args.skill,
                agents: args.agents.unwrap_or_else(|| {
                    if args.skill {
                        vec![InstallAgentArg::Codex, InstallAgentArg::Claude, InstallAgentArg::Kilo, InstallAgentArg::Opencode]
                    } else {
                        vec![InstallAgentArg::Cursor, InstallAgentArg::Claude, InstallAgentArg::Codex]
                    }
                }).into_iter().map(Into::into).collect(),
                location: args.location.into(),
                dry_run: args.dry_run,
                auto_allow: args.auto_allow,
            },
        )
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Uninstall(args) => commands::uninstall::run(commands::uninstall::UninstallArgs {
            install_dir: args.install_dir,
            bin_dir: args.bin_dir,
            yes: args.yes,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Index(args) => commands::index::run(&cli.repo_root, args.docs_only, args.fail_on_partial).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Watch(args) => commands::watch::run(
            &cli.repo_root,
            commands::watch::WatchRunArgs {
                interval: std::time::Duration::from_millis(args.interval_ms),
                debounce: std::time::Duration::from_millis(args.debounce_ms),
                once: args.once,
                initial_index: !args.no_initial_index,
                docs_only: args.docs_only,
            },
        )
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Slice(args) => commands::slice::run(
            &cli.repo_root,
            &args.requirement,
            args.json,
            args.call_depth,
        )
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Impact(args) => {
            let format = if args.json {
                commands::impact::ImpactFormat::Json
            } else {
                args.format.into_command_format()
            };
            // Empty head ref tells the engine to diff `--base` against the
            // working tree (uncommitted changes) rather than a committed range.
            let head = if args.worktree {
                ""
            } else {
                args.head.as_str()
            };
            commands::impact::run(&cli.repo_root, &args.base, head, format, args.output).map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Check(args) => {
            let exit = commands::check::run(&cli.repo_root, args.json, args.fail_on_warning)?;
            Ok(exit_code(exit))
        }
        Commands::Context(args) => commands::context::run(
            &cli.repo_root,
            &args.requirement,
            !args.no_snippets,
            args.json,
        )
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Connect(args) => match args.sub {
            ConnectSub::Propose(p) => {
                commands::connect::run_propose(&cli.repo_root, p.out.as_deref(), p.pretty)
                    .map(|()| exit_code::EXIT_SUCCESS)
            }
            ConnectSub::Apply(a) => {
                let exit =
                    commands::connect::run_apply(&cli.repo_root, a.candidates, a.dry_run, a.json)?;
                Ok(exit_code(exit))
            }
        },
        Commands::Export(args) => {
            commands::export::run(&cli.repo_root, args.format.into()).map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Candidate(args) => match args.sub {
            CandidateSub::List(a) => {
                let mode = if a.all {
                    commands::candidate::ListMode::All
                } else {
                    commands::candidate::ListMode::Pending
                };
                commands::candidate::run_list(&cli.repo_root, mode, a.json).map(|()| exit_code::EXIT_SUCCESS)
            }
            CandidateSub::Show(a) => {
                let format = if a.json {
                    commands::candidate::CandidateShowFormat::Json
                } else {
                    a.format.into_command_format()
                };
                let exit = commands::candidate::run_show(&cli.repo_root, &a.id, format)?;
                Ok(exit_code(exit))
            }
            CandidateSub::Review(a) => {
                let status = if a.accept {
                    graphity_engine::ReviewStatus::Accepted
                } else if a.reject {
                    graphity_engine::ReviewStatus::Rejected
                } else if a.needs_changes {
                    graphity_engine::ReviewStatus::NeedsChanges
                } else if a.pending {
                    graphity_engine::ReviewStatus::Pending
                } else {
                    anyhow::bail!(
                        "one of --accept / --reject / --needs-changes / --pending is required"
                    );
                };
                let reviewer = a.reviewer.clone().or_else(|| std::env::var("USER").ok());
                let exit = commands::candidate::run_review(
                    &cli.repo_root,
                    &a.id,
                    commands::candidate::ReviewArgs {
                        status,
                        reviewer: reviewer.as_deref(),
                        note: a.note.as_deref(),
                        answered: a.answers.clone(),
                        json: a.json,
                    },
                )?;
                Ok(exit_code(exit))
            }
        },
        Commands::Logic(args) => {
            let exit = commands::logic::run(&cli.repo_root, args.json, args.only_risks)?;
            Ok(exit_code(exit))
        }
        Commands::Propose(args) => commands::propose::run(commands::propose::ProposeRunArgs {
            repo_root: cli.repo_root.clone(),
            format: args.format.into_command_format(),
            out: args.out,
            pretty: args.pretty,
            max_modules: args.max_modules,
            max_entry_points: args.max_entry_points,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::BusinessDoc(args) => {
            commands::business_doc::run(commands::business_doc::BusinessDocRunArgs {
                repo_root: cli.repo_root.clone(),
                format: args.format.into_command_format(),
                out: args.out,
                include_proposed: args.include_proposed,
                include_rejected: args.include_rejected,
                pretty: args.pretty,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Graph(args) => commands::graph::run(commands::graph::GraphRunArgs {
            repo_root: cli.repo_root.clone(),
            format: args.format.into(),
            view: args.view.into(),
            out: args.out,
            focus: args.focus,
            include_risks: args.include_risks,
            include_candidates: args.include_candidates,
            max_nodes: args.max_nodes,
            pretty: args.pretty,
            include_noise: args.include_noise,
            include_evidence: args.include_evidence,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Search(args) => {
            // `--json` legacy flag wins when explicit; otherwise honour `--format`.
            let format = if args.json {
                commands::search::SearchFormat::Json
            } else {
                args.format.into_command_format()
            };
            commands::search::run(commands::search::SearchRunArgs {
                repo_root: cli.repo_root.clone(),
                query: args.query,
                code: args.code,
                file: args.file,
                line: args.line,
                depth: args.depth,
                limit: args.limit,
                kinds: args.kind,
                format,
                output: args.output,
                include_noise: args.include_noise,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::DeadCode(args) => {
            commands::dead_code::run(commands::dead_code::DeadCodeRunArgs {
                repo_root: cli.repo_root.clone(),
                min_confidence: args.min_confidence.into_engine(),
                include_tests: args.include_tests,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Similar(args) => commands::similar::run(commands::similar::SimilarRunArgs {
            repo_root: cli.repo_root.clone(),
            focus_symbol_id: args.node,
            min_tokens: args.min_tokens,
            min_cluster_size: args.min_cluster_size,
            mode: args.mode.into(),
            min_similarity: args.min_score,
            shingle_k: args.shingle_k,
            max_pairwise: args.max_pairwise,
            format: args.format.into(),
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::SelectTests(args) => {
            // Empty head ref diffs `--base` against the working tree, mirroring
            // `impact --worktree` so the two git-diff analyses behave the same.
            let head = if args.worktree {
                String::new()
            } else {
                args.head
            };
            commands::select_tests::run(commands::select_tests::SelectTestsRunArgs {
                repo_root: cli.repo_root.clone(),
                base_ref: args.base,
                head_ref: head,
                include_dependent: args.include_deps,
                max_propagation_depth: args.max_depth,
                format: args.format.into(),
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Features(args) => commands::features::run(commands::features::FeaturesRunArgs {
            repo_root: cli.repo_root.clone(),
            max_clusters: args.max_clusters,
            max_propagation_depth: args.max_depth,
            min_cluster_size: args.min_cluster_size,
            format: args.format.into(),
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::GraphDiff(args) => {
            commands::graph_diff::run(commands::graph_diff::GraphDiffRunArgs {
                base_db: args.base_db,
                head_db: args.head_db,
                base_repo_root: args.base_repo_root,
                head_repo_root: args.head_repo_root,
                format: args.format.into(),
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Questions(args) => {
            commands::questions::run(commands::questions::QuestionsRunArgs {
                repo_root: cli.repo_root.clone(),
                max_per_category: args.max_per_category,
                format: args.format.into(),
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Dashboard(args) => {
            commands::dashboard::run(commands::dashboard::DashboardRunArgs {
                repo_root: cli.repo_root.clone(),
                out: args.out,
                workspace: args.workspace,
                source: args.source,
                registry: args.registry,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Facts(args) => {
            let purity = match args.purity {
                Some(s) => Some(commands::facts::parse_purity(&s)?),
                None => None,
            };
            commands::facts::run_facts(commands::facts::FactsRunArgs {
                repo_root: cli.repo_root.clone(),
                include_types: args.include_types,
                purity,
                max: args.max,
                max_evidence: args.max_evidence,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Purity(args) => {
            let only = match args.only {
                Some(s) => Some(commands::facts::parse_purity(&s)?),
                None => None,
            };
            commands::facts::run_purity(commands::facts::PurityRunArgs {
                repo_root: cli.repo_root.clone(),
                include_types: args.include_types,
                only,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Constants(args) => {
            let kind = match args.kind {
                Some(s) => Some(commands::constants::parse_kind(&s)?),
                None => None,
            };
            commands::constants::run(commands::constants::ConstantsRunArgs {
                repo_root: cli.repo_root.clone(),
                include_types: args.include_types,
                include_trivial: args.include_trivial,
                min_occurrences: args.min_occurrences,
                kind,
                max: args.max,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Contract(args) => commands::contract::run(commands::contract::ContractRunArgs {
            repo_root: cli.repo_root.clone(),
            tables_only: args.tables_only,
            keys_only: args.keys_only,
            json: args.json,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::PortCoverage(args) => {
            commands::port_coverage::run(commands::port_coverage::PortCoverageRunArgs {
                source_db: args.source_db,
                target_db: args.target_db,
                include_types: !args.callables_only,
                include_extra: args.include_extra,
                include_generated: args.include_generated,
                include_tests: args.include_tests,
                include_synthetic: args.include_synthetic,
                normalize_names: args.normalize_names,
                ignore_case: args.ignore_case,
                port_map: args.port_map,
                exclude: args.exclude,
                source_include: args.source_include,
                source_exclude: args.source_exclude,
                max: args.max,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::RouteCoverage(args) => {
            commands::route_coverage::run(commands::route_coverage::RouteCoverageRunArgs {
                source_db: args.source_db,
                target_db: args.target_db,
                suffix_segments: args.suffix_segments,
                include_extra: args.include_extra,
                exclude: args.exclude,
                max: args.max,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::GraphEquiv(args) => {
            commands::graph_equiv::run(commands::graph_equiv::GraphEquivRunArgs {
                source_db: args.source_db,
                target_db: args.target_db,
                source_scope: args.source_scope,
                target_scope: args.target_scope,
                callables_only: args.callables_only,
                ignore_case: args.ignore_case,
                normalize_names: args.normalize_names,
                include_generated: args.include_generated,
                include_tests: args.include_tests,
                max: args.max,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Ingest(args) => commands::ingest::run(commands::ingest::IngestRunArgs {
            workspace: args.workspace.clone(),
            source: args.source.clone(),
            registry: args.registry.clone(),
            semantic_worker: args.semantic_worker.clone(),
            worker_args: args.worker_args.clone(),
            model: args.model.clone(),
            mode: args.mode.clone(),
            max_calls: args.max_calls,
            worker_timeout: args.worker_timeout,
            worker_external: args.worker_external,
            allow_external: args.allow_external,
            ocr_worker: args.ocr_worker.clone(),
            ocr_worker_args: args.ocr_worker_args.clone(),
            ocr_external: args.ocr_external,
            media_worker: args.media_worker.clone(),
            media_worker_args: args.media_worker_args.clone(),
            media_consent: args.media_consent,
            media_external: args.media_external,
            max_media_calls: args.max_media_calls,
            jobs: args.jobs,
            json: args.json,
            worker_network: args.worker_network,
            worker_write_roots: args.worker_write_roots.clone(),
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Workspace(args) => match args.action {
            WorkspaceAction::Create { slug, name, registry } => {
                let mut registry = open_onboarding_registry(registry)?;
                let ws = registry.create_workspace(&slug, name.as_deref().unwrap_or(&slug))?;
                println!("{}", ws.id);
                Ok(exit_code::EXIT_SUCCESS)
            }
        },
        Commands::Project(args) => match args.action {
            ProjectAction::Add { workspace, slug, name, registry } => {
                let mut registry = open_onboarding_registry(registry)?;
                let project = registry.add_project(&workspace, &slug, name.as_deref().unwrap_or(&slug))?;
                println!("{}", project.id);
                Ok(exit_code::EXIT_SUCCESS)
            }
        },
        Commands::Source(args) => match args.action {
            SourceAction::Add { workspace, project, name, path, kind, registry } => {
                let kind = match kind.as_str() {
                    "mixed" => graphity_store::registry::SourceKind::Mixed,
                    "code" => graphity_store::registry::SourceKind::Code,
                    "documentation" => graphity_store::registry::SourceKind::Documentation,
                    _ => return Err(exit_code::UserError("source kind must be mixed, code, or documentation".into()).into()),
                };
                let mut registry = open_onboarding_registry(registry)?;
                let source_root = path.canonicalize()?;
                let registry_dir = registry.path().parent().ok_or_else(|| exit_code::UserError("invalid registry path".into()))?.canonicalize()?;
                if registry_dir.starts_with(&source_root) {
                    return Err(exit_code::UserError("registry must be outside the source root".into()).into());
                }
                let source = registry.add_source(&workspace, project.as_deref(), &name, &path, kind)?;
                println!("{}", source.id);
                Ok(exit_code::EXIT_SUCCESS)
            }
            SourceAction::AddView { workspace, base, name, path, label, registry } => {
                let mut registry = open_onboarding_registry(registry)?;
                let view_root = path.canonicalize()?;
                let registry_dir = registry.path().parent().ok_or_else(|| exit_code::UserError("invalid registry path".into()))?.canonicalize()?;
                if registry_dir.starts_with(&view_root) {
                    return Err(exit_code::UserError("registry must be outside the source root".into()).into());
                }
                let (source, view) = registry.add_view(&workspace, &base, &name, &path, &label)?;
                println!("{}", serde_json::json!({"source_id": source.id, "slug": source.slug, "base_source_id": view.base_source_id, "label": view.label, "kind": view.kind.as_str()}));
                Ok(exit_code::EXIT_SUCCESS)
            }
            SourceAction::Views { workspace, base, registry } => {
                let registry = open_onboarding_registry(registry)?;
                let rows: Vec<_> = registry.list_views(&workspace, base.as_deref())?.into_iter().map(|(s, v)| serde_json::json!({"source_id": s.id, "slug": s.slug, "root": s.root_path, "base_source_id": v.base_source_id, "label": v.label, "kind": v.kind.as_str(), "enabled": s.enabled})).collect();
                println!("{}", serde_json::Value::Array(rows));
                Ok(exit_code::EXIT_SUCCESS)
            }
            SourceAction::SwitchView { workspace, view, label, registry } => {
                let mut registry = open_onboarding_registry(registry)?;
                let v = registry.relabel_view(&workspace, &view, &label)?;
                println!("{}", serde_json::json!({"source_id": v.source_id, "label": v.label, "note": "run `ingest` for this view to reconcile the graph with the new revision"}));
                Ok(exit_code::EXIT_SUCCESS)
            }
            SourceAction::RemoveView { workspace, view, yes, registry } => {
                if !yes {
                    return Err(exit_code::UserError("remove-view deletes the view's graph data; pass --yes to confirm".into()).into());
                }
                let mut registry = open_onboarding_registry(registry)?;
                let ws = registry.resolve_workspace(&workspace)?;
                let src = registry.resolve_source(&ws.id, &view)?;
                if registry.view_of(&src.id)?.is_none() {
                    return Err(exit_code::UserError("source is not a revision view".into()).into());
                }
                let mut store = graphity_store::Store::open(registry.workspace_db_path_checked(&ws)?)?;
                store.migrate()?;
                let removed = store.remove_source(&src.id)?;
                registry.remove_view(&ws.id, &src.id, true)?;
                println!("{}", serde_json::json!({"removed_source_id": src.id, "graph_rows_removed": removed}));
                Ok(exit_code::EXIT_SUCCESS)
            }
        },
        Commands::Events(args) => commands::orchestrate::events(args).map(|()| exit_code::EXIT_SUCCESS),
        Commands::VerifyPlan(args) => commands::orchestrate::verify_plan(args).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Onboard(args) => commands::orchestrate::onboard(args).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Release(args) => commands::orchestrate::release(args).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Intel(args) => commands::intel::run(args).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Snapshot(args) => commands::snapshot::run(args.action).map(|()| exit_code::EXIT_SUCCESS),
        Commands::Backup(args) => {
            let registry_path = match args.registry { Some(path) => path, None => commands::ingest::default_registry()? };
            let registry = graphity_store::registry::Registry::open_read_only(&registry_path)?;
            let passphrase = backup_passphrase(args.passphrase_env.as_deref())?;
            graphity_store::backup::backup_workspace(&registry, &args.workspace, &args.destination, passphrase.as_deref())?;
            println!("Backup created at {}", args.destination.display());
            if let Some(keep) = args.retention {
                let workspace = registry.resolve_workspace(&args.workspace)?;
                let root = args.destination.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
                let removed = graphity_store::backup::apply_backup_retention(&root, &workspace.id, keep)?;
                println!("Retention: kept newest {keep}, removed {} old bundle(s)", removed.len());
                for path in removed { println!("  removed {}", path.display()); }
            }
            Ok(exit_code::EXIT_SUCCESS)
        },
        Commands::Restore(args) => {
            let passphrase = backup_passphrase(args.passphrase_env.as_deref())?;
            graphity_store::backup::restore_workspace_backup(&args.bundle, &args.destination, passphrase.as_deref())?;
            println!("Restored to {}; check source freshness before use", args.destination.display());
            Ok(exit_code::EXIT_SUCCESS)
        },
        Commands::Query(args) => {
            let mut request = graphity_engine::workspace_query::QueryRequest::new(args.workspace, args.query);
            request.project = args.project;
            request.source = args.source;
            request.limit = args.limit;
            request.max_depth = args.max_depth;
            request.cursor = args.cursor;
            request.verify_freshness = args.verify_freshness;
            commands::query::run(&request, args.registry)
        },
        Commands::SchemaIndex(args) => {
            commands::schema_index::run(commands::schema_index::SchemaIndexRunArgs {
                repo_root: cli.repo_root.clone(),
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::SuggestTests(args) => {
            commands::suggest_tests::run(commands::suggest_tests::SuggestTestsRunArgs {
                repo_root: cli.repo_root.clone(),
                include_types: args.include_types,
                only_pure: args.only_pure,
                min_priority: args.min_priority,
                max: args.max,
                json: args.json,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::FeaturePack(args) => {
            commands::feature_pack::run(commands::feature_pack::FeaturePackRunArgs {
                repo_root: cli.repo_root.clone(),
                path: args.path,
                requirement: args.requirement,
                max_evidence: args.max_evidence,
                text: args.text,
            })
            .map(|()| exit_code::EXIT_SUCCESS)
        }
        Commands::Stats(args) => commands::stats::run(commands::stats::StatsRunArgs {
            repo_root: cli.repo_root.clone(),
            json: args.json,
            reset: args.reset,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Jobs(args) => commands::ops::jobs(commands::ops::JobsArgs {
            repo_root: cli.repo_root.clone(),
            workspace: args.workspace,
            registry: args.registry,
            limit: args.limit,
            json: args.json,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Audit(args) => commands::ops::audit(commands::ops::AuditArgs {
            registry: args.registry,
            limit: args.limit,
            json: args.json,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Trace(args) => commands::trace::run(commands::trace::TraceRunArgs {
            repo_root: cli.repo_root.clone(),
            query: args.query,
            max_depth: args.depth,
            max_nodes: args.max_nodes,
            max_seeds: args.seeds,
            include_noise: args.include_noise,
            json: args.json,
        })
        .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Effects(args) => commands::effects::run_effects(&cli.repo_root, &args.query, args.json)
            .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Writers(args) => commands::effects::run_writers(&cli.repo_root, &args.table, args.json)
            .map(|()| exit_code::EXIT_SUCCESS),
        Commands::Completions(args) => {
            // #113 — emit a shell-completion script. The `Cli::command()` AST
            // is rebuilt so the generated script reflects every subcommand and
            // flag without a hand-maintained list.
            use clap::CommandFactory;
            let mut cmd = Cli::command();
            clap_complete::generate(args.shell, &mut cmd, "graphity", &mut std::io::stdout());
            Ok(exit_code::EXIT_SUCCESS)
        }
        Commands::Doctor => {
            let exit = commands::doctor::run(&cli.repo_root)?;
            Ok(exit_code(exit))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// issues2.md #58: `--json` is a legacy alias for `--format json`.
    /// Passing both an explicit `--format` and `--json` used to silently
    /// pick JSON; it must be a hard parse error instead.
    #[test]
    fn json_flag_conflicts_with_explicit_format() {
        for argv in [
            vec!["graphity", "search", "foo", "--format", "html", "--json"],
            vec!["graphity", "impact", "--format", "mermaid", "--json"],
            vec![
                "graphity",
                "candidate",
                "show",
                "x",
                "--format",
                "text",
                "--json",
            ],
        ] {
            let err = Cli::try_parse_from(&argv)
                .expect_err(&format!("{argv:?} must be rejected as conflicting"));
            assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
        }
    }

    /// Each flag alone keeps working — back-compat for existing scripts.
    #[test]
    fn json_flag_alone_and_format_alone_still_parse() {
        assert!(Cli::try_parse_from(["graphity", "search", "foo", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "search", "foo", "--format", "html"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "impact", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "candidate", "show", "x", "--json"]).is_ok());
    }

    /// #114: an empty / whitespace-only positional id or query must be a parse
    /// error (clap usage, exit 2), not forwarded to the engine as a zero-hit
    /// query or a downstream unwrap.
    #[test]
    fn empty_positional_arguments_are_rejected() {
        for argv in [
            vec!["graphity", "trace", ""],
            vec!["graphity", "slice", ""],
            vec!["graphity", "context", ""],
            vec!["graphity", "candidate", "show", ""],
            vec!["graphity", "candidate", "review", "", "--accept"],
            vec!["graphity", "trace", "   "],
        ] {
            assert!(
                Cli::try_parse_from(&argv).is_err(),
                "{argv:?}: empty positional must be rejected"
            );
        }
        // Non-empty values still parse.
        assert!(Cli::try_parse_from(["graphity", "trace", "selectFoo"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "slice", "REQ-1"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "candidate", "show", "c1"]).is_ok());
    }

    #[test]
    fn effects_and_writers_accept_json_and_reject_empty_targets() {
        assert!(Cli::try_parse_from(["graphity", "effects", "shop.Action.run", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "writers", "t_stock", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["graphity", "effects", " "]).is_err());
        assert!(Cli::try_parse_from(["graphity", "writers", ""]).is_err());
    }

    /// #91: the file-output flag is `--out` on every command; `--output`
    /// remains a back-compat alias on the two commands that historically used
    /// it (`search`, `impact`).
    #[test]
    fn out_flag_is_unified_with_output_alias() {
        assert!(Cli::try_parse_from(["graphity", "graph", "--out", "g.json"]).is_ok());
        for flag in ["--out", "--output"] {
            assert!(
                Cli::try_parse_from(["graphity", "search", "q", flag, "s.html"]).is_ok(),
                "search must accept {flag}"
            );
            assert!(
                Cli::try_parse_from(["graphity", "impact", flag, "i.json"]).is_ok(),
                "impact must accept {flag}"
            );
        }
    }

    /// #112: `select-tests` and `impact` are both git-diff analyses; their
    /// default base ref must be unified so switching commands is not a trap.
    #[test]
    fn select_tests_and_impact_share_default_base_ref() {
        let select_base = match Cli::try_parse_from(["graphity", "select-tests"])
            .unwrap()
            .command
        {
            Commands::SelectTests(a) => a.base,
            other => panic!("expected select-tests, got {other:?}"),
        };
        let impact_base = match Cli::try_parse_from(["graphity", "impact"])
            .unwrap()
            .command
        {
            Commands::Impact(a) => a.base,
            other => panic!("expected impact, got {other:?}"),
        };
        assert_eq!(select_base, "origin/main");
        assert_eq!(select_base, impact_base, "default base ref must be unified");
    }

    /// `impact` and `select-tests` are both git-diff analyses; `impact` grew a
    /// `--worktree` flag to run on uncommitted edits, so `select-tests` must
    /// accept it too — otherwise switching between the two is a trap (#112).
    #[test]
    fn select_tests_accepts_worktree_like_impact() {
        assert!(
            Cli::try_parse_from(["graphity", "select-tests", "--base", "HEAD", "--worktree"])
                .is_ok(),
            "select-tests must accept --worktree for parity with impact"
        );
        let worktree = match Cli::try_parse_from(["graphity", "select-tests", "--worktree"])
            .unwrap()
            .command
        {
            Commands::SelectTests(a) => a.worktree,
            other => panic!("expected select-tests, got {other:?}"),
        };
        assert!(worktree, "--worktree must set the worktree flag");
    }
}
