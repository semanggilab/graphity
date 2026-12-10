# Impact Analysis and Test Selection

```bash
graphity --repo-root /path/to/repo impact --base main
graphity --repo-root /path/to/repo select-tests --base main
```

- `impact` identifies dependents affected by current changes; run it before
  proposing edits and after implementation to scope verification.
- `select-tests` picks a conservative graph-derived test subset for the
  changed slice; it suggests, it does not prove.
- MCP variant: the `impact` tool accepts `worktree: true` to analyze current
  uncommitted tracked changes without requiring a throwaway commit (`mcp.md`).
- After docs, requirements, tests or public-API changes, check drift via
  `traceability.md`.
- Pair with `context-retrieval.md` to gather what the affected area needs
  before editing.
