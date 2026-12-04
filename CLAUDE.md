# CLAUDE.md

> This file gives Claude Code (or any AI pair-programmer) the collaboration conventions and context for the GroundGraph-derived codebase. Read it first at the start of a new session.

## Project overview

**GroundGraph (upstream foundation; Graphity evolves from it)** is a non-invasive code-context layer tool. The current code builds a code graph (nodes/edges/evidence) under the `.groundgraph/` directory of the target repository. **Graphity goal: store runtime data in `~/.graphity/` (see the parent AGENTS.md §11.2 and docs/spec/03-data-model.md) and stop writing into indexed repositories; `.groundgraph/` is legacy upstream behavior, to be migrated in T1.03.**

- **Languages**: Rust (workspace of 6 crates) + Dart sidecar + webui (vanilla JS + 3d-force-graph)
- **Core constraints**: no `unsafe`, zero clippy warnings, non-invasive (do not modify indexed source/Git state; runtime data is written only to `~/.graphity/`; the legacy upstream `.groundgraph/` awaits migration in T1.03), test-driven (TDD), commit messages in English
- **MSRV**: 1.89 (`File::lock`); pinned toolchain 1.96 (see `rust-toolchain.toml`)
- **Size**: about 91,750 lines of Rust; 12 tree-sitter languages + Dart/SCIP overlay

## Collaboration conventions

### Code review workflow

GroundGraph uses a **multi-round parallel agent review** pattern. The user drives each round of the "find new issues → verify → archive" loop:

1. **Dispatch agents**: when the user says "find N new ones", the lead reviewer dispatches 3-5 parallel agents (split by module or angle); each agent receives a summary list of previous batches to avoid duplicates
2. **Cross-deduplicate**: the lead reviewer merges candidates from all agents, removes items duplicating earlier batches, and selects up to the target count
3. **Write to the issues file**: new findings are appended to the issues file for the corresponding batch
4. **User handles them**: the user addresses items in code (TDD fix / mark by-design / mark false positive / defer to a dedicated effort)
5. **Verify and archive**: when the user says "handled, please verify", the lead reviewer checks that the code reflects the resolution, moves closed items to the archive file, and keeps only active items in the main issues file

### Issues file organization

| File | Role | Content |
|---|---|---|
| `issues.md` — the single review file (active #63-#240 + archive appendix #1-#80) | All unhandled issues #63–#240 (150 items), ordered by number |
| `issues.md` archive appendix section |
| `CLAUDE.md` | Collaboration conventions | This file — review methodology, constraint baseline, common commands |

**Active total**: 150 (as of 2026-06-13). Closed and archived total: 103 (30 + 30 + 18 + 12 + 13).

### Numbering rules

- Every issue has a **globally unique number**, starting at #1 and increasing consecutively, never reused
- Numbering is continuous across batches (batch 1: 1–30, batch 2: 31–60, … batch 6: 181–210)
- Handled items **keep their numbers** (archiving does not release numbers), to ease cross-file references

### Severity levels

| Level | Criterion |
|---|---|
| **High** | Triggerable in production; affects data correctness or security |
| **Medium** | Edge conditions, significant performance/design defects |
| **Low** | Micro-optimizations, latent hazards, refactoring fragility |

### Standard format for each issue

```markdown
### N. Short title

- **Location**: `crates/.../foo.rs:line_start-line_end`
- **Problem**: concrete description (including the trigger scenario)
- **Suggestion**: direction of the fix
- (optional) short code snippet
```

### Verdict categories when verifying

| Verdict | Meaning |
|---|---|
| **Valid, fixed via TDD** | Code changed, with a failing test written first |
| **By design** | The current behavior is intentional (e.g. forward-looking variants, performance trade-offs) |
| **False positive** | Wrong premise arithmetic, unreachable branch, or inconsistent with actual code behavior |
| **Deferred to dedicated effort** | Valid but needs its own change (e.g. serde_yaml migration touching 30 files) |
| **Already covered by an earlier fix** | Same root cause as another fixed item |

## Key constraint baseline (judge violations against this during review)

- **No `unsafe`** (grepping for `unsafe` should hit only under `target/`)
- **Zero clippy warnings** (`cargo clippy --workspace --all-targets -- -D warnings`)
- **Non-invasive**: Graphity must not modify indexed source code or Git state; runtime data is written only to `~/.graphity/` (during the transition, upstream code still writes `.groundgraph/`; do not widen that write scope before migration). Pay special attention to any `std::fs::write` / `Command::new` path
- **Test-driven**: new behavior must first have a failing test; bug fixes must first have a reproducing test
- **Hand-written scanners must be total**: any UTF-8 input must not panic and must be deterministic (see `crates/groundgraph-engine/tests/p25_scanner_totality_proptest.rs`)
- **Multi-language coverage**: 12 tree-sitter languages (rust/typescript/python/go/java/swift/c/cpp/csharp/ruby/php/kotlin) + Dart/SCIP overlay. A new language must be wired into the `call_idents_of` and `every_language_spec_opts_into_the_call_resolver` guard tests

## Common commands

```bash
# Full gate check (same as CI)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Large-repository performance benchmarks (spring-framework / django / TypeScript compiler)
# See docs/codegraph-benchmark-and-roadmap.md

# Run specific test layers
cargo test --workspace --test p23_totality_proptest   # scanner totality
cargo test --workspace --test p25_scanner_totality_proptest
cargo test --workspace --test repositories           # store decoding matrix
```

## Top 10 known high-priority active issues (across all batches)

| Priority | No. | File | One-line summary |
|---|---|---|---|
| 1 | #81 | issues.md | release_scan rsync actually synced `OPENAI_API_KEY` into scratch; clean up immediately |
| 2 | #82 | issues.md | 🟢 Closed out: macOS codesign/notarytool/stapler script framework in place, awaiting the publisher's Developer ID certificate (env-gated, not a code blocker) |
| 3 | #133 | issues.md | dist README tells users to configure the retired LSP |
| 4 | #138 | issues.md | ✅ Closed: `node_fts(optimize)` after rebuild + regression test; BM25 no longer degrades as segments accumulate |
| 5 | #139 | issues.md | Missing `PRAGMA foreign_keys=ON` (deferred; needs a table rebuild) |
| 6 | #181 | issues.md | git_diff u32 overflow; a single malicious diff header panics |
| 7 | #184 | issues.md | `time 0.3.41` CVE-2026-25727; `cargo update` fixes it with no other changes |
| 8 | #187 | issues.md | `.groundgraph.yaml` `*_command` fields have no allowlist = config RCE |
| 9 | #186 | issues.md | docs/lsp/treesitter: multiple `read_to_string` calls without a size limit |
| 10 | #70 | issues.md | ✅ Closed: migrated to `serde_yml 0.0.13` (noyalib backend); `serde_yaml`/`unsafe-libyaml` removed from Cargo.lock |

## Things not to do

- Do not append details of handled items to the main `issues*.md` file — write the verdict of closed items into the matching `issues*-archive.md`
- Do not reuse archived numbers
- Do not skip clippy (even "just test code")
- Do not write into indexed repositories, nor outside `~/.graphity/` and (during the transition) `.groundgraph/` (unless the user explicitly authorizes `--output`)
- Commit messages are in English (owner decision; Conventional Commits, with the task ID when applicable)

## Updating this file

Update this CLAUDE.md whenever the review workflow, file organization, or constraint baseline changes. It is loaded automatically at the start of a new session.
