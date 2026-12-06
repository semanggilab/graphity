# Engineering intelligence — T2.05

Read-only analyses over the workspace graph (scope rules apply: revision views
are excluded unless selected; results are always `partial`/`freshness: unknown`
until freshness is verified).

```bash
groundgraph intel --workspace w [--project p] [--source s] \
  [--rules rules.json] [--changed src/a.rs --changed src/b.rs] [--baseline release-1.3]
```

| Section | What it reports | Never claims |
|---|---|---|
| `traceability` | per requirement (`R1`, `REQ-12`, Requirement/AcceptanceCriterion nodes): `traced` / `partial` / `missing`, missing classes, linked implementation and test nodes, edge ids | that a linked test passes; that a candidate link is verified; that a missing link means absence |
| `drift` (with `--baseline`) | links that existed in a snapshot where only the implementation or only the requirement changed, or the linked node disappeared | defects — these are review prompts |
| `test_selection` (with `--changed`) | candidate tests reachable (≤ 4 hops, either direction, candidate links included) with the evidence path and `fact`/`candidate` certainty; `fallback_full_suite` + reasons when a path is unindexed, has no linked test, the index is stale/truncated, or the scope has no tests | coverage or test results |
| `architecture` | edges violating owner-supplied `layering` rules | anything without a rule |
| `security` | code under owner-supplied `sensitive_prefixes` with no linked test within two hops | vulnerabilities |

Rules JSON (`deny_unknown_fields`, ≤ 64 KiB, prefixes relative, no `..`):

```json
{"layering":[{"name":"ui-not-auth","from_prefix":"src/ui/","forbidden_prefix":"src/auth/"}],
 "sensitive_prefixes":["src/auth/"]}
```

Limits: 100k nodes / 400k edges analysed (then `truncated` and fallback), 500
findings per section. Heuristic requirement-id detection only (`R1`, `REQ-12`).
