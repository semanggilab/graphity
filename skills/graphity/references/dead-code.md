# Dead-Code Candidates

Use `dead-code` only as a candidate report. It is not an automatic deletion
tool and must not be presented as proof that a symbol is removable.

```bash
graphity --repo-root /path/to/repo dead-code
graphity --repo-root /path/to/repo dead-code --json --min-confidence high
graphity --repo-root /path/to/repo dead-code --include-tests
```

Interpretation:

- `high`: private, unreachable, no inbound usage edges; still needs manual
  review.
- `medium`: public, lifecycle-like, constructor/class, or otherwise externally
  reachable.
- `low`: weak evidence such as a dead island or orphan test; use for triage,
  not deletion.

Tune only Graphity-owned config (`dead_code.entrypoints` / `ignore` /
`public_api_roots` in `.graphity.yaml`). Never ask the user to add
`@used`/`@business`/comments to satisfy analysis.
