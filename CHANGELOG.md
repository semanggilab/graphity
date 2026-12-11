# Changelog

## [1.0.5] - 2026-12-11

### Ingest budget and worker timeout

- `--max-calls` and the deep-mode budget now reach the semantic adapter:
  `policy.max_calls` was hardwired to the 100-call default, so a larger
  `--max-calls` value (or `--mode deep`'s 4× multiplier, the same budget the
  controller enforces) still stalled at 100 model calls per run. The adapter
  budget is now synced with the route policy exactly as
  `Controller` computes it.
- New `--worker-timeout SECS` flag (minimum 1, default unchanged at 30)
  overrides the hardcoded semantic worker timeout, so long sections and slow
  LLM endpoints stop failing with "worker timed out and was killed" and no
  longer burn retries against a 30-second ceiling.

## [1.0.4] - 2026-12-11

### Worker fixes (issues #272, #273)

- Spawned workers (`--semantic-worker`, `--ocr-worker`, `--media-worker` and
  the config-driven worker) receive `PATH` and `HOME` again after the
  environment clear, so the bundled `semantic-worker.sh` finds `claude`/
  `codex` on the user PATH instead of failing with "no backend" (#272).
- The bundled `semantic-worker.sh` is sandbox-safe: the OpenAI-compatible
  request payload is built without shell heredocs/temp files, which the
  T3.02 worker sandbox (deny-all writes, no `TMPDIR`) made impossible
  (#273); worker configuration is delivered via `--worker-arg KEY=VALUE`.

### New config fields (semantic section)

- `semantic.backend_url` — OpenAI-compatible endpoint handed to the worker as
  `OPENAI_BASE_URL` (project `./.graphity.yaml` overrides global
  `config.yaml` per field). Example: Z.AI (`https://api.z.ai/api/paas/v4`)
  now works with plain `graphity ingest … --mode semantic` and no flags.
- `semantic.api_key_file` — path to a file holding the API key, handed over
  as `OPENAI_API_KEY_FILE`, so credentials never appear in process arguments.

## [1.0.3] - 2026-12-10

### Installer and skill

- `graphity install-skill` now bundles the semantic worker
  (`scripts/semantic-worker.sh`) alongside `SKILL.md`, and installs the Kilo
  skill under `.kilo/skills/graphity` (previously `.kilocode/skills`).
- `skills/graphity/SKILL.md` is restructured into a compact router with 18
  on-demand reference modules and config-shape templates (measured
  instruction-context reduction of 52–64% for simple workflows in the
  committed skill-architecture benchmark).

### Semantic worker (opt-in LLM layer)

- Config-driven worker for `graphity ingest`: with `semantic.enabled: true` in
  `$GRAPHITY_HOME/config.yaml` or `./.graphity.yaml` (fields: `model`,
  `backend`, `write_roots`), any non-structural mode runs the installed
  `semantic-worker.sh` automatically (sandboxed, env-cleared, explicit
  `--semantic-worker` still wins; the indexed repo's config is never read).
- `semantic-worker.sh` backends: `claude -p` headless, `codex exec` headless,
  or any OpenAI-compatible `chat/completions` endpoint; model overrides come
  from the config (`GRAPHITY_SEMANTIC_MODEL`).
- New Graphify backend worker (`graphify-worker.py`): translates the audited
  Graphify revision's node/edge output into verbatim-grounded concepts with
  offline frozen-result validation and fail-closed sandbox errors
  (`audit/T1.06-graphify-integration-2026-12-10.md` in the specification).

### Release engineering

- Windows x86_64 artefacts: `release.yml` builds and publishes
  `graphity-<version>-windows-x86_64.zip` (+ `.sha256`) on every release;
  checksum files are written with LF endings; README documents native Windows
  install and the WSL path.
- CI: the self-hosted macOS job falls back to a directly installed toolchain
  when the rustup proxy is absent; `graphity-mcp` protocol tests fall back to
  the workspace target dir for the CLI binary; `.cargo/audit.toml` mirrors the
  deny.toml advisory ignores for local `cargo audit` runs.

## [1.0.2] - 2026-12-10

### Broadened ORM and framework indexing (R29; T4.01–T4.03)

- **TypeScript/JS**: NestJS `@Controller`/`@Get`/`@Post`/… routes land as `HttpRoute` nodes; TypeORM `@Entity` classes land as `DbTable` nodes with mapped column names; `schema.prisma` models become `DbTable` nodes (honouring `@@map`/`@map`); Prisma-client delegate calls (`prisma.<model>.<op>()`) link their callables to the mapped tables as `Candidate`/`Proposed` `persists_to` edges.
- **Declarative ORM models in every supported language** become `DbTable` nodes: SQLAlchemy (Python), GORM struct tags + `TableName()` overrides (Go), EF Core attribute mapping (C#), Laravel Eloquent `$table`/`$fillable` (PHP), ActiveRecord + `db/schema.rb` (Ruby), SeaORM entities and Diesel `table!` DDL (Rust), drift tables and floor entities (Dart), Exposed table objects and JPA/Room entities (Kotlin). Implicit table names follow each framework's snake-plural convention and are tagged `orm-implicit`; explicit names win; embedded `CREATE TABLE` DDL coverage is unchanged.
- **Fixes found by the adverse verification checks**: EF Core no longer merges multiple classes of one file into the first `[Table]` mapping; Eloquent classes without the `Model` base on the declaration line are no longer treated as models; a `schema.prisma` model block that never closes is skipped instead of half-parsed; commented-out `// CREATE TABLE …` in source files no longer fabricates phantom tables.
- Verification: integration targets `t4_01b`/`t4_02b`/`t4_03b` (positive/adverse/regression fixtures) are mapped into and passed by the scripted verification gate (ADR-014) at the released commit; ledger T4.01.B/T4.02.B/T4.03.B and RTM R29 are `verified`.

## [Unreleased]

### Modular agent skill: one core skill with on-demand reference modules

- **`skills/graphity/SKILL.md` is restructured from a 401-line monolith into a ~130-line router**: purpose, core rules, runtime resolution (CLI vs MCP), scope resolution (workspace vs repository mode in one decision table), intent routing (which `references/*.md` to read per task), execution policy, workflow composition and a concrete reporting policy.
- **18 reference modules under `skills/graphity/references/`** carry the per-domain instructions (workspace, indexing, freshness, query, code-intelligence, document-intelligence, semantic-extraction, impact-analysis, context-retrieval, traceability, porting, business-candidates, dead-code, graph-export, history, administration, mcp, troubleshooting); detailed instructions now load only when the routed workflow needs them instead of always occupying agent context.
- **`graphity install --skill` now installs the full skill tree** (SKILL.md, semantic worker, and all reference modules) for agents/codex/claude/kilo/opencode targets, keeping validate-before-write and never-overwrite semantics; covered by a new `skill_install` test (TDD).
- **Templates** for the documented config shapes live in `skills/graphity/assets/templates/` (port alias map, semantic-worker opt-in config, MCP client config).
- **Fixes from the skill review**: the activation description is narrowed; workspace and repository scope rules are consolidated instead of scattered; the semantic-worker, porting and MCP details moved out of the always-loaded core; the "prefer graph over grep" rule is framed as *Graph First, Source Verified* (graph first, source read for validation/editing); business-candidate summaries follow the user's language instead of defaulting to Chinese; the reporting policy lists concrete deliverables instead of a generic checklist.
- **Measured with `eval/agent-bench/skill_arch`** (method, raw runs and validity limits in its README): instruction context for simple (1–2 module) workflows drops 52–64% vs the monolithic skill (target >= 50%, all pass; the 3-module onboarding composite cuts 40.2% and is reported as a miss); routing accuracy 53/54 = 98.1% (target >= 95%) under the final route definitions on claude-haiku — the eval also caught and fixed a real routing-table under-route (document ingest now routes to `document-intelligence.md` + `workspace.md`, matching that module's own cross-pointer) and drove a "smallest set" selection rule into the skill. A fresh routing run against the final artifact is pending provider weekly quotas (reset 2026-12-14).
- Added: `semantic.backend_url` and `semantic.api_key_file` config fields (project `./.graphity.yaml` overrides global `config.yaml` per field) so OpenAI-compatible endpoints like Z.AI work on the config-driven auto-worker route without `--worker-arg` flags — e.g. `backend: openai`, `backend_url: https://api.z.ai/api/paas/v4`, `api_key_file: .graphity/zai.key`, `model: glm-5.3`, then plain `graphity ingest ... --mode semantic` (locked by new `auto_worker` tests; verified end-to-end against a local mock).
- Fixed: the bundled `semantic-worker.sh` used shell heredocs, which the T3.02 worker sandbox denies (no writable temp dir), so every explicit invocation failed with `cannot build request payload` (issue #273); the script is now heredoc-free (`python3 -c`) and additionally accepts configuration as `--worker-arg KEY=VALUE` entries plus an API-key file (`OPENAI_API_KEY_FILE`, default `~/.graphity/zai.key`), and prefers the `openai` backend when `OPENAI_BASE_URL`/key is configured (e.g. Z.AI: `OPENAI_BASE_URL=https://api.z.ai/api/paas/v4`, `GRAPHITY_OPENAI_MODEL=glm-5.3`). No `--worker-write-root` needed.
- Fixed: explicit `--semantic-worker` / `--ocr-worker` / `--media-worker` workers ran with a fully cleared environment, so the bundled `semantic-worker.sh` could not find `claude`/`codex` (issue #272); workers now receive `PATH` and `HOME` after the security `env_clear()` — secrets still never pass (locked by a new `command_provider` test and verified end-to-end with a PATH/HOME-checking stub worker).
- **Split deferred** (ADR-0005): `graphity-porting` / `graphity-assurance` skills are NOT created; separation requires evidence of genuinely independent workflows (repeated isolated use, diverging instructions, measurable routing cost that references cannot express).
- Engine, CLI, database, API and command semantics are unchanged; the MCP packaging contract test still pins `SKILL.md` to the live launch command and advertised tools. macOS package validation now requires the shipped skill to contain its 18 reference modules.

### Graphity T3 scope: REST API, auth, SDK, installer (implemented; scripted verification gate)

- **T3.07/T3.10** versioned REST API `/api/v1` (`graphity-api` binary, dependency-free HTTP server): workspaces, projects, query (cursor pagination + freshness), stats, async build -> 202 -> `/jobs/{id}` polling, stable error envelope, hand-maintained OpenAPI 3.1 at `/api/v1/openapi.json`, contract tests pinning the document to the dispatcher (`docs/api.md`).
- **T3.08** bearer-token auth with workspace scopes: unknown tokens are 401s, out-of-scope workspaces are 403s (cross-workspace access fails closed); per-token fixed-window rate limits (429), header/body caps, TLS reverse-proxy guidance and the additive-only version policy (`docs/api.md`).
- **T3.09** official Rust SDK `graphity-sdk`: typed errors (`SdkError::Api{status,code,message}`), query/build/job-poll/stats, additive compatibility pinned by tests, runnable `examples/query.rs` with the CLI exit-code contract.
- **T3.04/T3.05** tiered performance budgets with CI regression gate (`scripts/perf_budget.sh`, `perf-budget.yml`) and on-demand SVG graph export with escaping and node caps (`graphity graph --format svg`).
- **T3.06** installer hardening: offline installs (`GRAPHITY_LOCAL_DIST`), automatic rollback when a fresh install fails its smoke test, license notices (`LICENSE-MIT`, `LICENSE-APACHE`, `THIRD_PARTY_NOTICES.md`) shipped in every package and validated on install (`tests/t3_06a_install.rs`, `scripts/generate_notices.sh`).
- **T3.02/T3.03** provider permission sandbox enforcement (Seatbelt/seccomp/Landlock, fail-closed) and backup retention, job metrics, audit events.

### Graphity T2 scope (implemented; scripted verification gate pending)

- **T2.01/T2.02** PDF/DOCX/PPTX/XLSX extraction with page/slide/cell anchors, opt-in OCR, and consented vision/transcription workers with explicit coverage (`docs/graphity-office-media.md`).
- **T2.03** isolated branch/worktree revision views: `source add-view|views|switch-view|remove-view`, registry schema v2, ADR-0003 (`docs/graphity-revision-views.md`).
- **T2.04** content-addressed snapshots, historical query, diff, retention and GC: `snapshot ...`, graph schema v12, ADR-0004 (`docs/graphity-history.md`).
- **T2.05** `intel`: traceability coverage, drift, conservative test selection, architecture and security checks (`docs/graphity-intelligence.md`).
- **T2.06** `events`, `verify-plan`, `onboard`, `release` and read-only MCP tools for agent workflows (`docs/graphity-integration.md`).
- Fixed: flaky `command_provider` oversize check (SIGPIPE race).

### Documentation and packaging

- Added `docs/graphity-overview.md`, `docs/graphity-workspace.md` and ADR-0002; documented `GRAPHITY_*` variables and the query partial exit code `4`.
- Added `.graphity/requirements/` (T1–T3 requirement statements, R01–R28) and removed the legacy `.groundgraph/requirements/` dogfood files.
- Replaced `skills/groundgraph` with `skills/graphity` (release scripts, package validation and the MCP contract test follow); rebranded `packaging/macos` docs and the webui visible text.

## [0.1.0] - 2026-12-06

First Graphity release (T1 stage; modules T1.01–T1.12, milestones M1.1–M1.4, all
independently verified by the scripted exact-commit verification gate).

### Graphity T1 scope

- **Workspace-isolated knowledge graph engine**: local-first SQLite + FTS5
  storage; one graph database per workspace; project/source filters intersect
  when supplied; no implicit cross-workspace retrieval.
- **Indexing and extraction**: text and structured documents (Markdown and
  configured structured formats), file and section level delta re-extraction
  (one section edit re-extracts only changed/invalidated sections), adaptive
  routing with zero model calls in structural mode, partial and budget-exhausted
  runs reported, never silently dropped.
- **Reconciliation**: entity/relationship/evidence reconciliation and
  contradiction flagging; inferred links stay candidates and never pass as
  verified implementation.
- **Query interfaces**: typed query service with FTS and traversal, bounded
  freshness verification with explicit partial coverage reporting, CLI commands
  and MCP schemas (workspace-scoped search and graph statistics), filters and
  limits respected.
- **Backup and recovery**: `backup`/`restore` commands with writer locks,
  checksum and SQLite integrity validation, owner-only bundle permissions, and
  crash-injection tested rollback; schema migration path via backup-restore.
- **Onboarding and pilot packaging**: workspace/project/source onboarding flow
  with private-registry enforcement, deterministic local pilot bundle script
  with checksums (`scripts/package_t1_local.sh`), synthetic T1 benchmark
  harness recording raw samples only (`scripts/benchmark_t1.sh`), migration
  guide in README.
- **Quality gates**: pinned Rust 1.96.0 toolchain; every T1 task verified by
  `scripts/verify_gate.sh` from a clean `git archive` export (fmt, check,
  clippy `-D warnings`, full workspace tests, task-mapped tests); evidence
  archived outside the repo; status ledger tracks verification per task.

### Out of scope for T1

PDF/Office/media ingestion, concurrent branch/worktree views of indexed
projects, history, REST/public SDK, visualization and full installer are later
stages (T2/T3).

## [0.3.1] - 2026-07-18

### 修复

- **子进程超时死锁**（#271，High）：`index` 在子进程超时杀树后不再无条件 join 管道读取线程——逃逸进程组的孙进程（dartdev / analysis_server 类守护进程）持有管道不关，会导致 `groundgraph index` 在 Linux 上永久挂起而非按预算降级。同时修复 `dart_sidecar` 与 `scip_runner` 两处同模式路径。
- CI：lint-and-test 任务安装 Dart SDK，Dart 金标测试在双平台真实运行（修复 main 自 2026-07-08 起的既有红）。

## [0.3.0] - 2026-07-18

### 预编译发布（头条）

- **GitHub Releases 预编译二进制**：打 `v*` tag 自动构建四个平台产物，用户免 Rust 工具链——macOS universal（aarch64+x86_64 lipo）、Linux x86_64/aarch64（musl 静态）、Windows x86_64（MSVC zip）。每包含 `groundgraph` + `graphity-mcp` 双二进制、Dart analyzer sidecar 源码、`skills/groundgraph`、校验和。macOS 包保留 Developer ID 签名/公证钩子（secrets 就位即启用）。
- `cargo package`/`cargo publish` 修复：webui 资产内化进 `graphity-cli` 包（`include_str!` 不再引用 crate 外文件），crates.io 发布链打通。

### 正确性与数据契约（破坏变更）

- **schema 迁移 005**（#151/#152/#188/#190）：`nodes`/`edge_assertions` 删除从未使用的 `source_hash`/`index_generation` 列，删除死表 `slice_cache`；旧库自动迁移、数据保留。
- **边身份契约**（#205）：边 ID 改为 `edge::{kind}::{source}::{len}:{from}::{to}`——同 `(kind,from,to)` 不同来源的边不再互相覆盖；UPSERT 增加 certainty 防降级。旧格式 ID 在下次 `groundgraph index` 时自动清理。
- **`Confidence` newtype**（#168/#63 根治）：confidence 由类型保证有限且 ∈[0,1]（NaN 无法表示），serde 线格式不变（裸数字）；手改 `candidates.yaml` 的越界/`.nan` 值在加载时自动净化。
- **`Node` 写入边界校验**（#168）：`start_line > end_line` 的节点在 store 写入时被拒绝（`StoreError::InvalidNode`）。
- **退出码契约**（#233/#115/#232）：0 成功 / 2 用户错误（参数非法、无工作区、未找到、check 发现 error、index 部分失败）/ 70 内部错误；7 处 `--format` 改 ValueEnum；`index` 新增 `--fail-on-partial`。**脚本依赖旧"几乎全 1"行为的需要适配。**
- **路径安全**（#145/#242/#263）：22 份 storage 路径解析副本收敛为单一 `confine_under_root`，engine 侧统一获得 `..` 逃逸防护。

### 新功能

- `groundgraph doctor`：环境诊断（git/SCIP/LSP/Dart/graph.db/配置），带可操作建议（#116）。
- `groundgraph completions <shell>`：bash/zsh/fish/powershell/elvish 补全脚本（#113）。
- 可观测性（#127/#230/#231/#234）：tracing 日志（`-v`/`-vv`/`-q`/`RUST_LOG`）、`index` 进度指示（TTY spinner / 非 TTY 静默）、`--help` 新增 Environment 段 + `docs/environment.md`。
- webui 中英双语：`?lang=`/localStorage/浏览器语言三级解析，右上角切换（#175）。
- 解析器：Rust `macro_rules!` 节点 + 宏调用边（#123）；C# LINQ 调用捕获与 partial class 跨文件合并（#125）；新增 csharp/ruby/php/kotlin/cpp/c 六语言测试 fixture（#238）。
- CLI `--help`：36 个子命令分组（Setup/Query/Graph/…）+ 高频命令 Examples（#128）。

### 性能

- search 热路径（#143/#144/#156）：评分并行化 + token 借用 + lowercase 缓存，8000 节点基准下 -16%～-44%（criterion 基准随仓：`cargo bench`）。
- ingest（#137）：孤儿清理从每 indexer 一次全表扫收敛为整个 ingest 一次。
- 其他：requirement evidence 批查（#158）、`ScannedRef` Arc<str>（#160）、`explain_symbol` JSON 单遍分桶（#162）。

### 基础设施与供应链

- rusqlite 0.32→0.40（#213，内嵌 SQLite 同步升级）。
- SCIP 反序列化 protobuf→prost（#229），构建免系统 protoc。
- RUSTSEC 清零（4 项）：anyhow 1.0.103、crossbeam-epoch 0.9.20、serde_yml→serde_norway（#70 的替代品自身也不维护，二次迁移）、indicatif 0.18（number_prefix）。`cargo deny check` 全绿零豁免。
- engine 公共入口改为 typed `EngineError`（#166）；12 语言 adapter 调用收集骨架去重（#130）；子进程瞬时失败指数退避重试（#217，`GROUNDGRAPH_SUBPROCESS_RETRY_*` 可调）。
- 测试基建：golden 脚手架共享（#236）、单测覆盖棘轮入 CI（#221）、命名规范入 CONTRIBUTING（#239）。

### 升级注意

- `.groundgraph/graph.db` 打开时自动应用迁移 005（列删除、死表删除），无需手工干预；边 ID 新格式在下次 `index` 后完全生效。
- 外部脚本若解析 CLI 退出码，请按新契约（0/2/70）调整。
