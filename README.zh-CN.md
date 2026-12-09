<div align="center">

# Graphity

**Semanggi 出品的本地优先统一知识图谱引擎。**

Graphity 把源代码、文档、需求、概念、架构与测试连接成一张带证据的图，让 AI 智能体和人拿到**有依据、可追溯**的上下文，而不是靠猜。它绝不修改被索引的源文件。

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#许可证)
[![Rust](https://img.shields.io/badge/rust-1.96-orange.svg)](rust-toolchain.toml)

[English](README.md) · **简体中文** · [Bahasa Indonesia](README.id-ID.md)

> **状态：正在准备 v1.0.0。已发布的二进制见 [GitHub Releases](https://github.com/semanggilab/graphity/releases)。** Graphity 基于 GroundGraph 构建（见[致谢](#致谢与上游)）。crate、库与可执行文件（`graphity`、`graphity-mcp`）使用 Graphity 名称；仓库模式使用 `.graphity.yaml` 和 `.graphity/`；部分 `GROUNDGRAPH_*` 环境变量仍沿用上游名称。

**文档：** 所有指南、ADR 与参考文档见[文档索引](docs/README.md)。

</div>

---

---

## Graphity 是什么？

多数工具只索引代码，或只索引文档。Graphity 为项目的所有组成部分构建**同一张**知识图谱，回答*「这是为了什么、有什么证明、结论有多新」*。

### 核心概念

- **工作区（Workspace）** —— 强制隔离边界。每个工作区一个逻辑图数据库，不存在隐式的跨工作区检索。工作区模式的运行时数据位于 `~/.graphity/`（`$GRAPHITY_HOME`），在被索引仓库之外。
- **项目与数据源** —— 工作区包含项目；项目包含数据源（代码仓库、文档目录、混合）。数据源可在整个工作区共享。省略 `--project` 时检索所有已授权项目与共享数据源；项目与数据源过滤条件取交集。
- **节点与边构成的图** —— 文件、章节、符号、需求、概念、测试等（节点），由调用、引用、实现、验证、文档说明等关系（边）相连，存储于 SQLite，并提供 FTS5 全文检索。
- **来源与证据** —— 每条结论都保留来源、版本、新鲜度与覆盖范围。确定性、声明式、推断式结论相互区分；推断出的链接或已关联的测试，绝不当作「已验证实现」或「测试通过」。
- **天然增量** —— 按文件和章节跟踪变化。无变化的更新不会调用任何抽取器或模型；过期或不完整的结果会明确标示。
- **先结构，必要时再语义** —— 始终先做结构抽取（如 tree-sitter、文档解析器）。可选的模型辅助抽取在预算与策略约束下只产出有依据的*候选*，而非事实；不可信内容只当数据，不当指令。
- **本地优先、非侵入** —— 默认使用精确匹配、FTS/BM25 与图检索，不依赖向量嵌入/RAG。Graphity 不修改被索引的源文件或 Git 状态。

### 架构

```mermaid
flowchart TD
  subgraph IF["接口层"]
    CLI["CLI"]
    MCP["MCP (stdio)"]
    API["REST / Rust SDK"]
  end
  CLI --> SVC
  MCP --> SVC
  API --> SVC
  SVC["服务层<br/>工作区范围 + 授权"] --> REG[("registry.sqlite<br/>工作区、项目、数据源")]
  SVC --> Q["查询服务<br/>精确 + FTS/BM25 + 图"]
  SVC --> J["摄取协调器<br/>增量检测、预算"]
  J --> S["结构抽取器<br/>文档、tree-sitter"]
  J -.-> W["可选语义 worker<br/>有界、经校验"]
  S --> N["规范化<br/>规范标识、模式校验"]
  W -.-> N
  N --> R["解析器<br/>证据、矛盾检测"]
  R --> D["增量写入器<br/>单写者、原子提交"]
  D --> DB[("graph.sqlite + FTS5<br/>每个工作区一个")]
  Q --> DB
  classDef planned stroke-dasharray: 5 5
```

阅读说明（实线表示当前已有；虚线表示可选或规划中）：

- **接口层** —— CLI 与 stdio MCP 服务调用同一个服务层。REST 与 Rust SDK 已提供。
- **注册表** —— 一个小型 SQLite 文件，记录工作区、项目和数据源，只存元数据。每个请求在任何检索之前先绑定到某一个工作区。
- **摄取路径** —— 协调器检测文件/章节增量，先运行结构抽取器；可选的有界语义 worker 只产生*候选*。抽取器只返回类型化批次，绝不直接写图。
- **规范化 → 解析 → 写入** —— 标识规范化，关系与证据对账（矛盾会标出而不是合并），每个工作区由单一写入者原子提交并同步更新 FTS。只有提交成功后才发布新的 generation。
- **查询** —— 只读取已提交的快照，先应用范围限制，返回带新鲜度与证据的有界结果。

### GroundGraph 与 Graphify 的结合

<p align="center"><img src="docs/images/graphity-arch-1.svg" alt="Graphity 以 GroundGraph 做结构抽取，并借鉴 Graphify 的语义抽取概念。" width="420"></p>

Graphity 把两种思路合并为一个引擎：

- **来自 GroundGraph** —— 原生 Rust 的结构抽取（tree-sitter、文档扫描器）、带证据的 SQLite 图、检索与影响分析。这是 Graphity 所构建的代码基础。
- **来自 Graphify** —— *语义抽取*的概念：用模型从偏叙述性的内容中提取概念与关系。Graphity 以提供方适配器的形式采用这一概念；模型输出始终只是有依据的*候选*，不是事实，并受预算和策略约束。

随后由统一的关系解析器连接代码、文档、需求与测试，增量 delta 引擎只持久化发生变化的部分。目前尚未集成也未审计任何 Graphify 代码或 API；现在只支持通用的本地命令 worker。

### 分层

<p align="center"><img src="docs/images/graphity-arch-2.svg" alt="Graphity：位于 GroundGraph 基础之上的扩展层，目标是 GroundGraph 的原位替换。" width="420"></p>

Graphity 构建于 GroundGraph 基础之上，目标是成为 **GroundGraph 的原位替换（drop-in replacement）**：保留基础的各项能力，并在其上增加自己的扩展层。crate 与二进制已使用 Graphity 名称；原位兼容仍是尚未验证的目标。

- **Graphity 扩展层** —— 工作区与项目管理、增量 delta 控制器、跨项目关系解析、查询范围与访问控制，以及被索引仓库的版本视图。
- **GroundGraph 基础** —— 核心模型与证据、代码与文档抽取、分析与检索、需求追踪、测试与影响分析。
- **存储** —— 每个工作区一个 SQLite 知识图谱，带 FTS5 与证据。

接口包括 CLI、MCP、REST 与 Rust SDK。第一张图把存储写作「SQLite / LadybugDB」；按目前计划，SQLite + FTS5 是唯一权威存储，并未承诺替代图存储。

### 路线图

| 阶段 | 目标 | 范围 |
|---|---|---|
| T1 | v0.1.0 | 工作区/项目/数据源模型、SQLite + FTS5、文本与结构化文档、代码结构、语义抽取、文件与章节增量、对账、CLI 与 MCP、备份/恢复 |
| T2 | v0.2.0 | PDF/Office/多媒体、被索引项目的并发分支/worktree 视图、历史、更深的工程智能 |
| T3 | v1.0.0 | 提供方生态、生产级安全、可观测性、按需可视化、安装器、REST 与公开 SDK |

T1–T3 的开发已完成，v1.0.0 正在准备发布。参见[文档与多媒体](docs/graphity-office-media.md)、[版本视图](docs/graphity-revision-views.md)、[历史](docs/graphity-history.md)、[工程智能](docs/graphity-intelligence.md)和[集成](docs/graphity-integration.md)指南。

### 继承自上游的代码智能能力


大多数「代码智能」工具回答的是*「这个符号在哪」*。Graphity 还回答*「这段代码是**为了什么**、有什么能证明它」*。

它把仓库索引成一张 SQLite 图：**节点**（符号、文件、文档、需求、测试、路由、数据库表……）和**边**（调用、引用、实现、验证、持久化……），且每条边都带**证据**。在这张图之上，提供代码检索、影响分析、死代码检测、行为事实抽取，以及一套「AI 提候选 → 人确认」的业务逻辑沉淀流程。

- **非侵入（零写回）。** Graphity 绝不编辑、注解或提交你的代码。索引缓存位于配置的工作目录；人工声明和迁移工作包应独立保存、版本管理，不能当缓存删除。
- **区分证据与候选。** 启发式调用以 candidate/proposed 保存；导出保留来源和置信度。未知调用尚未完整收录，不能把没有连线当作不存在。
- **AI 提候选，人确认。** 业务逻辑候选由代码/文档/测试事实生成，必须经人工审阅后才成为权威。
- **分层、多语言。** 进程内 tree-sitter 后端覆盖广度（Rust、TypeScript、Python、Go、Java、C、C++、Swift、C#、Ruby、PHP、Kotlin）外加 Dart 分析器 sidecar；**可选**的 SCIP/LSP 叠加层在你需要的地方补上精确的调用/引用边。

> Graphity **不是**更快的 grep。它是检索之上的一层：意图对齐、可追溯、文档/代码漂移。它能自举——Graphity 索引自己的 Rust 源码。

新版 [代码证据工作台](webui/README.md) 支持局部依赖、原始断言和迁移核对；[本轮设计审查](docs/design-review-2026-09-26.md) 列出了已修复问题与仍缺的语义能力。

Java 已补逐调用点清单、JDK 编译期类型解析和按服务限定的 Feign 候选关联。配置与签名 ID 升级见 [Java 结构层](docs/java-semantics.md)。

Spring Data JPA 继承 CRUD 现在可投影候选表副作用：须有编译器确认的 `JpaRepository` 接收者和精确源码实体的 `@Entity` / 显式 `@Table` 证据。区分读取、删除、可能新增或更新（`upsert`）；`save` 不证明已 INSERT，更不证明数据库原子 upsert。仅有共享 `CrudRepository` 方法名不能认定 JPA 存储。详见 [覆盖边界](docs/java-semantics.md#spring-data-jpa-crud-candidates)。

## 核心能力

- 🔎 **`search`** — 混合检索：结构打分（id/名称/路径/证据/邻接）**叠加 BM25 全文内容层**（代码正文、文档注释、markdown 正文），中英双语（CJK 二元组分词），每个命中附带一行定位片段。像 `byte boundary panic`、`错位竞争` 这类"词不在标识符里"的概念查询也能命中。
- 📋 **`check`** — 文档→代码漂移检测：文档引用了已不存在的路径/符号（`doc_stale_code_ref`）、孤儿需求自动给出**图上疑似实现**（`requirement_implementation_hint`）、声明链接断裂、缺验证测试。
- 🧭 **`trace`** — 端点 → 已索引的下游关系（可能含候选与截断）（controller → service → impl → SQL → 表）。
- 💥 **`impact`** — 一次 git diff 影响了哪些需求、文档、测试。
- 🪦 **`dead-code`** — 从任何入口都不可达的符号，带理由与置信度（绝不自动删除）。
- 🧪 **`facts` / `purity` / `constants` / `contract`** — 重构/移植用的静态行为线索；纯度与契约存在解析边界。
- 🧠 **`propose` / `candidate` / `logic`** — AI 业务逻辑证据包与人工审阅流程。
- 🔁 **`port-coverage` / `graph-equiv`** — 对照源图比较名称与结构，不证明业务行为等价。
- 📊 **`dashboard`** — 单文件离线 HTML 管理面板：概览 / 业务模块 / 功能簇 / 检查 / 死代码 / 待澄清 / 纯度一页聚合，浏览器直接打开（`file://`），无服务、无 CDN。
- 🔌 **MCP 服务** — 通过 Model Context Protocol 把图暴露给 AI 智能体；`get_subgraph` 保留断言的确定性、状态、置信度、元数据和来源，不在协议出口把候选变成事实。

在多语言大型代码库上实战验证：Redis（C，约 20 万行）索引约 11 秒；TypeScript 编译器仓库（2 万+ 文件）约 28 秒——并行解析 + 单文件解析预算，能扛住带故意语法错误的 fixture 语料；Django（Python）、gin（Go）、gson（Java/Maven）端到端验证。SCIP 富集支持增量——源码未变时直接复用上次 `.scip`，免去重跑类型检查器；搜索排序对 tests/tools/examples 降权，issue 式查询优先命中生产代码（用 Redis 真实 issues 验证）。

## 安装

### 快速安装（Linux 与 macOS）

```bash
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh
```

脚本会下载适用于当前平台（Linux x86_64 或 aarch64、macOS universal）的最新发布包，校验 SHA-256，解压到 `~/.local/opt/graphity/<版本>/`，并把 `graphity` 与 `graphity-mcp` 链接到 `~/.local/bin`。无需 root 权限，也不会修改你的 shell 配置；若 `~/.local/bin` 不在 `PATH` 中，脚本会打印需要添加的内容。运行时数据仍位于 `~/.graphity`，不在安装目录内。不支持 Windows。

可通过参数与环境变量指定版本或安装位置：

```bash
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh -s -- v1.0.0
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | GRAPHITY_INSTALL_DIR=/opt/graphity GRAPHITY_BIN_DIR=/usr/local/bin sh
```

支持 `GRAPHITY_VERSION`、`GRAPHITY_INSTALL_DIR`、`GRAPHITY_BIN_DIR` 与 `GRAPHITY_REPO`；bin 目录中已有、且并非本安装脚本创建的 `graphity` 不会被替换，除非设置 `GRAPHITY_FORCE=1`。把脚本交给 shell 之前请先阅读[安装脚本](scripts/install.sh)，或从 [GitHub Releases](https://github.com/semanggilab/graphity/releases) 下载发布包与 `.sha256` 文件自行校验。

如需移除已安装的二进制文件，先运行 `graphity uninstall`（仅打印计划），再运行 `graphity uninstall --yes`。它会删除安装目录下的所有版本，以及指向该目录的 `graphity` / `graphity-mcp` 链接；非本安装脚本创建的二进制、`~/.graphity` 运行时数据、各仓库的 `.graphity/` 目录以及已安装的 agent skill 均不会被触及。自定义布局请使用 `--install-dir` 与 `--bin-dir`（或 `GRAPHITY_INSTALL_DIR` / `GRAPHITY_BIN_DIR`）。

### 从源码构建

Graphity 是一个 Rust workspace（`rust-toolchain.toml` 已钉死工具链版本）：

```bash
git clone git@github.com:semanggilab/graphity.git
cd graphity

# 安装 CLI（`graphity`）与 MCP 服务（`graphity-mcp`）。
# `--locked` 会遵循已提交的 Cargo.lock，使构建可复现。
cargo install --locked --path crates/graphity-cli
cargo install --locked --path crates/graphity-mcp   # 可选，供 AI 智能体使用

# …或直接把二进制构建到 target/release/
cargo build --release
```

## 快速上手

完整指南见[文档索引](docs/README.md)。上面的 v1.0.0 固定版本安装示例将在该版本发布后可用。

使用 `graphity install --skill --location global` 为 Codex、Claude Code、Kilo Code 和 OpenCode 安装 skill。使用 `--agent codex,claude,kilo,opencode,agents` 选择目标，使用 `--location local` 安装到项目，并使用 `--dry-run` 预览。`agents` 目标位于项目或用户主目录的 `.agents/skills/graphity`。Skill 默认使用 CLI，也可按要求使用已配置的 MCP 服务。已有自定义 skill 不会被覆盖。

通过 MCP 安装时，以 `GRAPHITY_MCP_ALLOW_SKILL_INSTALL=1` 启动 `graphity-mcp --graphity`，然后调用 `install_skill` 并传入 `{"agent":"agents"}`。添加 `"dry_run":true` 可预览服务端用户主目录中的目标路径。详见 [MCP 指南](docs/graphity-mcp.md)。

工作区 ingest 支持文本和结构化文档，以及 PDF、DOCX、PPTX 和 XLSX，并按格式记录页、段落、幻灯片、表格或工作表位置。扫描版 PDF 需要显式配置 OCR worker。图像、音频与视频默认只记录文件头信息，内容分析需要媒体 worker、`--media-consent` 和非结构模式。视频转录不分析画面。覆盖范围与限制见[文档和多媒体指南](docs/graphity-office-media.md)。

### 工作区入门（Beta）

```bash
graphity workspace create my-workspace
graphity project add --workspace my-workspace my-project
graphity source add --workspace my-workspace --project my-project \
  --name docs --path /absolute/path/to/docs --kind documentation
graphity ingest --workspace my-workspace --source docs --mode structural
graphity query --workspace my-workspace --verify-freshness "search terms"
```

省略添加数据源时的 `--project` 可使其在工作区内共享。查询的范围、覆盖率和新鲜度限制见[工作区指南](docs/graphity-workspace.md)。

### 仓库模式

```bash
cd /path/to/your/repo

graphity init                    # 生成 .graphity.yaml + .graphity/graph.db
graphity index                   # 把文档 + 代码索引进图

graphity search "parse sql tables" # 带证据的命中排序
graphity dead-code                 # 不可达符号 + 理由
graphity trace UserController      # 某端点的完整下游链路
graphity propose                   # AI 业务逻辑证据包（含提示词）
graphity dashboard                 # 单文件离线 HTML 管理面板
```

仓库模式的图数据位于 `.graphity/`，其中也可能包含需要单独保留的人工声明和候选项。`graphity install` 可能写入智能体配置文件，Graphity 不修改被索引的源文件。

## 作为 Rust 库使用

Graphity 也可以作为 Rust 库嵌入到你的应用里。外部应用建议依赖
`graphity-engine` 并导入整理过的 `prelude`；底层模块仍然公开，供高级集成使用，
建议将 `prelude` 作为主要外部 API。

```toml
[dependencies]
anyhow = "1"

# 使用 git 依赖（暂无 crates.io 发布）：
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

crate 分层：

- `graphity-core`：图模型、证据、语言批次类型。
- `graphity-store`：SQLite 图存储。
- `graphity-engine`：初始化、索引、检索、检查、影响分析、上下文包和分析报告等高层工作流。

## 命令速查

完整且权威的列表请运行 `graphity --help`（或 `graphity <命令> --help`）。最常用的：

| 分类 | 命令 | 作用 |
| --- | --- | --- |
| **初始化** | `init`、`index` | 创建工作区；把文档 + 代码索引进图 |
| **导航** | `search`、`trace`、`graph`、`context`、`slice` | 找代码、追链路、渲染图、生成上下文包 |
| **总览** | `dashboard`、`features`、`stats` | 离线 HTML 管理面板；功能区聚类；命令账本 |
| **变更影响** | `impact`、`graph-diff`、`select-tests` | diff 影响面；图快照比对；该跑哪些测试 |
| **质量** | `dead-code`、`similar`、`check`、`questions` | 死代码、重复簇、一致性检查、待澄清问题 |
| **行为事实** | `facts`、`purity`、`constants`、`contract` | 分支/返回/空值、纯度普查、字面量目录、数据契约 |
| **业务意图** | `propose`、`candidate`、`logic`、`business-doc`、`connect` | 生成/审阅业务候选；渲染已确认文档 |
| **移植** | `port-coverage`、`route-coverage`、`graph-equiv`、`feature-pack`、`schema-index` | 对照源图比较名称与结构，不能替代回归验收 |

> 只读命令绝不改动源码。`dead-code`、`similar`、`select-tests` 等只**报告**——绝不替你删除或执行任何东西。

## 语言支持

| 层级 | 机制 | 语言 |
| --- | --- | --- |
| 广度（默认） | 进程内 **tree-sitter** | Rust、TypeScript、Python、Go、Java、C、C++、Swift、C#、Ruby、PHP、Kotlin |
| Dart | 内置**分析器 sidecar**（领域感知：Riverpod / Hive / 导航 / 内购） | Dart |
| 文档 | Markdown / RST / AsciiDoc / 需求 / ADR | `.md`、`.mdx`、`.rst`、`.adoc` |

在 `.graphity.yaml` 的统一 `languages:` 选择器里选语言，再跑 `graphity index`。

### 可选精确层（SCIP）

为得到精确的 `Calls`/`References` 边，`index` 时 Graphity 会按语言自动调用已安装的 SCIP indexer 并摄取结果。这是**可选**的——没有它你仍得到完整的结构图。

| 语言 | indexer | 安装 |
| --- | --- | --- |
| Rust | `rust-analyzer scip` | `rustup component add rust-analyzer` |
| Go | `scip-go` | `go install github.com/sourcegraph/scip-go/cmd/scip-go@latest` |
| TypeScript | `scip-typescript` | `npm i -g @sourcegraph/scip-typescript` |
| Python | `scip-python` | `npm i -g @sourcegraph/scip-python` |

indexer 缺失或失败时只是一条清晰、非致命的「仅结构图」提示——绝不报错。可用 `GROUNDGRAPH_SCIP_<LANG>_BIN`（如 `GROUNDGRAPH_SCIP_RUST_BIN`）指定具体二进制。

> **对钉了工具链的 Rust 仓库的提示：** `rust-analyzer` 的 rustup 代理会按仓库的 `rust-toolchain.toml` 解析；若该工具链没有该组件，运行 `rustup component add rust-analyzer`（针对该工具链）或设置 `GROUNDGRAPH_SCIP_RUST_BIN`。

## MCP 集成

`graphity-mcp` 是一个 [Model Context Protocol](https://modelcontextprotocol.io) 服务，把图（search、subgraph、impact、context pack、dead-code……）暴露给 AI 智能体。它使用 **stdio MCP**（标准本地传输，不是 SSE/HTTP）。让支持 MCP 的客户端指向该二进制：

```jsonc
{
  "mcpServers": {
    "graphity": {
      "command": "graphity-mcp",
      "args": ["--repo-root", "/path/to/your/repo"]
    }
  }
}
```

先准备目标仓库：

```bash
graphity --repo-root /path/to/your/repo init
graphity --repo-root /path/to/your/repo index
```

服务会暴露 7 个工具：`search_graph`、`get_subgraph`、`explain_symbol`、`impact`、`dead_code`、`context_pack`、`check_drift`。agent 审查当前未提交的 tracked 改动时，调用 `impact` 并传 `worktree: true`，语义与 `graphity impact --worktree` 一致。

更完整的客户端配置、工具选择策略和 agent 使用规则见 [Graphity for agents and MCP clients](docs/agent-mcp.md)。

## 配置

`graphity init` 会写出可编辑的 `.graphity.yaml`，关键段：

```yaml
storage:
  path: .graphity/graph.db   # 图缓存（可重建）
docs:
  paths: [docs, specs, adr]   # 文档/需求所在目录
  include: ["**/*.md", "**/*.mdx", "**/*.rst", "**/*.adoc"]
languages:                    # 统一、canonical 的语言选择器
  - id: rust
    paths: [crates]           # 该语言要扫描的根目录
enrichment:
  scip: true                  # 存在时自动调用 SCIP indexer
  analyzer: true              # Dart 分析器 sidecar（配置了 Dart 时）
```

> 顶层 `languages:` 列表才是 canonical 选择器。旧写法 `treesitter.languages:
> [rust]` 仍作为**向后兼容别名**生效，但仅当 `languages:` 缺省时——不要两者同时
> 设置（normalisation 时存在的 `languages:` 会清空该别名）。

## 工作原理

```
crates/
├── graphity-core      # 图领域模型：节点、边、证据、id
├── graphity-store     # SQLite 存储 + 迁移（.graphity/graph.db）
├── graphity-engine    # 索引器、扫描器、检索、分析（大脑）
├── graphity-lang-dart # Dart 语言支持
├── graphity-cli       # `graphity` CLI
└── graphity-mcp      # `graphity-mcp` 服务
```

`index` 先跑结构化 pass（tree-sitter / Dart），再由可选的 SCIP 叠加层把精确边绑定到已存在的符号上。读命令打开存储后查询图——开库时会幂等地兜底建好性能索引，因此即便刚升级完二进制，查询依然很快。

## 开发

文档索引：[`docs/README.md`](docs/README.md)。

```bash
cargo fmt --all                                          # 格式化
cargo clippy --workspace --all-targets -- -D warnings    # 静态检查（零警告策略）
cargo test --workspace                                   # 1000+ 测试
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

- 工具链钉在 [`rust-toolchain.toml`](rust-toolchain.toml)；CI（`.github/workflows/ci.yml`）在每次 push 上强制 fmt + clippy（`-D warnings`）+ 测试 + rustdoc。
- **测试驱动：** 新行为先写失败测试，再写让它通过的最小实现。
- 手写扫描器由 `proptest` 全域性测试守护（任意 UTF-8 → 不 panic、确定性）。
- 验收以**真实命令输出**为准，不以口头结论替代。
- 发布与 crates.io 检查见 [`docs/publishing.md`](docs/publishing.md)。

## 贡献

欢迎贡献——见 [CONTRIBUTING.md](CONTRIBUTING.md)。请保持零警告策略，并先写失败测试。

## 致谢与上游

Graphity 构建于 **[GroundGraph](https://github.com/kyanosq/groundgraph)**（The GroundGraph Authors）之上，它提供了 Rust 图基础：核心图模型、SQLite 存储、tree-sitter 索引器、检索、MCP 服务以及大部分 CLI。语义抽取的概念来自 Graphify（未包含 Graphify 代码）。Graphity 在此基础上扩展了工作区/项目/数据源模型、按数据源划分的摄取、文档与语义抽取，以及以来源为先的对账。衷心感谢 GroundGraph 作者；上游版权与许可声明均予保留（见 `LICENSE-MIT`、`LICENSE-APACHE`）。上游变更通过只读的 `upstream` 远端跟踪。Graphity 是独立项目，未获 GroundGraph 作者背书。

## 许可证

采用以下任一许可（二选一，与 GroundGraph 相同）：

- Apache License 2.0（[LICENSE-APACHE](LICENSE-APACHE)）
- MIT 许可（[LICENSE-MIT](LICENSE-MIT)）

除非你明确声明，否则你有意提交并被纳入本作品的任何贡献（按 Apache-2.0 定义），都将按上述双许可授权，不附加任何额外条款。

### 迁移工作包与验证

[迁移工作流](docs/migration-workflow.md)提供源码版本固定、多对多映射和实际回归结果检查。名称覆盖率仅用于盘点；未解析、过期或缺少独立预期的记录不能通过审查门。
