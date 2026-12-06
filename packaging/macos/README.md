# Graphity Precompiled Binary Package

> **Status:** Graphity v0.1.0 (T1) is tagged, but no signed binary release is documented here. These packages are produced by the
> release scripts in `scripts/` (`release_macos_universal.sh`,
> `release_linux.sh`, `release_windows.ps1`) from the Graphity source tree, and
> no signed or published Graphity release exists yet. Executables, archive
> names, `libexec/`, `tool/groundgraph_dart_analyzer/` and the
> `GROUNDGRAPH_*` environment variables keep the upstream GroundGraph names
> until the planned `graphity-*` rename, so the commands below use them.
> Graphity is built on [GroundGraph](https://github.com/kyanosq/groundgraph)
> (MIT OR Apache-2.0); `LICENSE-MIT`, `LICENSE-APACHE` and third-party notices
> must be kept with any redistributed package. Windows is not a supported
> target; build and verify on macOS arm64 or Linux before relying on a package.
>
> Graphity's workspace flow (`workspace`, `project`, `source`, `ingest`,
> `query`, `backup`, `restore`) stores data under `$GRAPHITY_HOME`
> (default `~/.graphity`), never in the install directory or an indexed
> repository. The legacy repository-mode commands described in the later
> sections still write `.groundgraph/` and are not yet migrated.

## Workspace quick start

```bash
groundgraph workspace create my-workspace
groundgraph project add --workspace my-workspace my-project
groundgraph source add --workspace my-workspace --project my-project \
  --name docs --path /absolute/path/to/docs --kind documentation
groundgraph ingest --workspace my-workspace --source docs --mode structural
groundgraph query --workspace my-workspace --verify-freshness "search terms"
groundgraph-mcp --graphity          # workspace-scoped MCP tools (set GRAPHITY_HOME)
```

Back up before upgrading: `groundgraph backup --workspace my-workspace <new-dir>`.
See `docs/graphity-workspace.md` in the source tree for details.

This package contains the prebuilt Graphity Rust CLI binaries (`groundgraph`
and `groundgraph-mcp`) for your platform — no Rust toolchain needed — plus the
Dart analyzer sidecar source that enables higher-precision Flutter/Dart
indexing. Platform notes: the **macOS** package is a universal binary (Apple
Silicon + Intel) with `bin/` shell wrappers; the **Linux** package is a static
musl binary with the same layout; the **Windows** package ships `bin/*.exe`
directly (no wrappers).

## Contents

```text
bin/groundgraph[.exe]
bin/groundgraph-mcp[.exe]
libexec/groundgraph          # macOS/Linux only
libexec/groundgraph-mcp      # macOS/Linux only
tool/groundgraph_dart_analyzer/
skills/graphity/
README.md
README-AI-SKILL.md
BUILD-INFO.txt
```

`bin/groundgraph` and `bin/groundgraph-mcp` are the user-facing entry points;
on macOS/Linux they are thin wrappers over the real binaries in `libexec/`, on
Windows they are the executables themselves. The Dart analyzer sidecar is
intentionally included as source under `tool/groundgraph_dart_analyzer/`. To
expose the graph to AI agents over MCP, point a stdio MCP client at
`bin/groundgraph-mcp` — no separate install needed.

## Install

macOS / Linux:

```bash
tar -xzf groundgraph-<VERSION>-<PLATFORM>.tar.gz
sudo cp -R groundgraph-<VERSION>-<PLATFORM> /usr/local/groundgraph
sudo ln -sf /usr/local/groundgraph/bin/groundgraph /usr/local/bin/groundgraph
sudo ln -sf /usr/local/groundgraph/bin/groundgraph-mcp /usr/local/bin/groundgraph-mcp   # optional, for AI agents
groundgraph --help
```

Windows (PowerShell):

```powershell
Expand-Archive groundgraph-<VERSION>-windows-x86_64.zip -DestinationPath "$env:LOCALAPPDATA\Programs\groundgraph"
$env:Path = "$env:LOCALAPPDATA\Programs\groundgraph\groundgraph-<VERSION>-windows-x86_64\bin;$env:Path"   # current session; add permanently via System Settings
groundgraph --help
```

Replace `<VERSION>` with the package version (e.g. `0.3.1`) and `<PLATFORM>`
with `macos-universal` / `linux-x86_64` / `linux-aarch64`.

If you do not want to use `/usr/local`, put the extracted directory anywhere
and add its `bin` directory to PATH.

## Supported languages (0.3.1)

Graphity indexes in two tiers. **Breadth** is always available (the
tree-sitter grammars are linked into the binary — no external tool, no
network). **Precision** call/reference edges come from an optional, offline
**SCIP overlay** that `index` auto-invokes when the indexer is installed.

> The standalone LSP tier for Go / Python / TypeScript / Java was **retired**
> (ADR-0001 §8.8); precision for those languages now comes from SCIP, not LSP.
> Swift still supports an optional `sourcekit-lsp` overlay, so `swift.lsp_command`
> remains meaningful when explicitly trusted by the operator.

| Tier | Mechanism | Languages |
|------|-----------|-----------|
| Breadth (default) | In-process **tree-sitter** | Rust, TypeScript, Python, Go, Java, C, C++, Swift, C#, Ruby, PHP, Kotlin |
| Dart | Bundled **`groundgraph_dart_analyzer`** sidecar (resolved AST, domain-aware) | Dart |
| Docs | Markdown / RST / AsciiDoc / requirements / ADR | `.md`, `.mdx`, `.rst`, `.adoc` |

### Optional precision overlay (SCIP)

For precise `Calls` / `References` edges, install a SCIP indexer for the
language; `index` runs it automatically and ingests the result. Without it
you still get the full structural graph plus heuristic call/reference edges.

| Language | Indexer | Install |
|----------|---------|---------|
| Rust | `rust-analyzer scip` | `rustup component add rust-analyzer` |
| Go | `scip-go` | `go install github.com/sourcegraph/scip-go/cmd/scip-go@latest` |
| TypeScript | `scip-typescript` | `npm i -g @sourcegraph/scip-typescript` |
| Python | `scip-python` | `npm i -g @sourcegraph/scip-python` |

Point Graphity at a specific indexer binary with `GROUNDGRAPH_SCIP_<LANG>_BIN`
(e.g. `GROUNDGRAPH_SCIP_RUST_BIN`).
A missing or failing indexer is a clear,
non-fatal "structure-only" note in the `index` output — never an error.

### Enable an opt-in adapter

`groundgraph init` writes every non-Dart adapter to `.groundgraph.yaml` with
`enabled: false` so a fresh workspace never pulls in unrelated languages.
To turn one on, edit the matching block (or the unified `languages:`
selector) and re-index. Example for a TypeScript project:

```yaml
typescript:
  enabled: true
  paths: [src, tests]   # roots where Graphity should look
  exclude: []
```

```bash
groundgraph --repo-root /path/to/repo index
# look for the `TypeScript index:` block in the output
```

Same shape for `swift`, `go`, `python`, `java` and the tree-sitter breadth
languages.

For Swift precision, install `sourcekit-lsp` through Xcode / Swift toolchains
and either keep auto-discovery or set the trusted operator environment variable
`GROUNDGRAPH_SWIFT_LSP_BIN`.
A repo-provided `swift.lsp_command` is ignored unless
`GROUNDGRAPH_TRUST_CONFIG_COMMANDS=1` is set for that workspace.

## Dart analyzer sidecar

For Flutter/Dart repositories, install a Dart or Flutter SDK on the machine:

```bash
dart --version
# or
flutter --version
```

When Dart is available, Graphity automatically probes the bundled sidecar at:

```text
tool/groundgraph_dart_analyzer/bin/groundgraph_dart_analyzer.dart
```

If Dart is unavailable, Graphity falls back to the lightweight scanner and
prints a skip reason. The fallback is usable, but less precise.

## Basic Usage

```bash
groundgraph --repo-root /path/to/repo init
groundgraph --repo-root /path/to/repo index
groundgraph --repo-root /path/to/repo check
groundgraph --repo-root /path/to/repo logic --only-risks
groundgraph --repo-root /path/to/repo graph --format html --view code
groundgraph --repo-root /path/to/repo graph --format html --view business
groundgraph --repo-root /path/to/repo search "purchase pro" --format html
groundgraph --repo-root /path/to/repo dead-code --json --min-confidence medium
```

HTML graph output defaults to:

```text
/path/to/repo/.groundgraph/export/graph.html
```

Search HTML output defaults to:

```text
/path/to/repo/.groundgraph/export/search-<query>.html
```

`dead-code` emits possible dead-code candidates with confidence and reasons.
It does not delete files and should not be treated as proof that code is
removable. Use `--include-tests` only when you want orphan test facts included;
test helper functions under `test/` are filtered from production findings.

## AI Candidate Flow

```bash
groundgraph --repo-root /path/to/repo connect propose --pretty --out /tmp/groundgraph-evidence.json
groundgraph --repo-root /path/to/repo candidate list
groundgraph --repo-root /path/to/repo candidate review <candidate-id> --accept --note "用户确认"
```

AI candidates are not confirmed business logic until a human reviews them.
Graphity does not require annotations in production code, tests, or docs.

## Uninstall

macOS / Linux:

```bash
sudo rm -f /usr/local/bin/groundgraph /usr/local/bin/groundgraph-mcp
sudo rm -rf /usr/local/groundgraph
```

Windows: remove the extracted directory and delete its `bin` entry from PATH.
