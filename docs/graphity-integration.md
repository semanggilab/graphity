# Lean Engineering / Semanggi integration — T2.06

Poll-based, read-only for agents; no daemon, network or background process.

| Command | Purpose | Writes |
|---|---|---|
| `events --workspace w [--since-generation N]` | `graphity.status.v1` event: generation, `changed`, stale/branch flags, per-source indexed/stale files, views, latest snapshot. `freshness` stays `unknown` until verified | nothing |
| `verify-plan --workspace w --requirement R1 [--changed path] [--baseline snap] [--rules f]` | controller: blockers (missing/partial traceability, drift, stale index, uncovered change), tests to run or full-suite fallback, evidence edge ids. `verification_status` is always `not_verified`; it never runs tests | nothing |
| `onboard --workspace w --path repo --name n [--apply]` | inspect an existing repo (bounded, no symlinks, skips build dirs and submodules), propose sources; `--apply` registers sources, submodules separately | registry only, never the repo, no indexing |
| `release --workspace w --source s --label v1 [--require R1] [--allow-partial] [--out f]` | gate, pin an immutable snapshot, emit a release evidence manifest (blockers overridden are recorded) | snapshot + optional new file |

MCP (read-only, no extra write authority): `get_status_event`, `plan_verification`,
`intel_report`, `list_snapshots`, `query_snapshot`, `diff_snapshots`. Mutations
(`onboard --apply`, `release`, `snapshot create`) are CLI-only.

Limits: the release gate considers index and traceability blockers, not test
results; it records graph state and evidence, it does not approve a release.
