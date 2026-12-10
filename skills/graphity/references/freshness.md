# Freshness and Graph Consistency

## Semantics

- `query` is partial with freshness `unknown` unless `--verify-freshness` is
  given; exit code 4 means partial/stale coverage (see `troubleshooting.md`
  and `docs/cli-exit-codes.md`).
- `current` describes file content when observed, not semantic completeness or
  a passing test. A missing link is not proof of absence.

## Verify before querying

```bash
graphity query --workspace my-workspace --verify-freshness "search terms"
```

Pass `--verify-freshness` whenever results must reflect the current sources;
treat unverified results as partial.

## Consistency checks

```bash
graphity --repo-root /path/to/repo check
graphity --repo-root /path/to/repo logic --only-risks
```

- Run `check` after indexing and before relying on the graph for answers.
- If freshness is stale, re-index (`indexing.md`) and re-check; do not present
  stale results as current.
- Report freshness and coverage warnings alongside results.
