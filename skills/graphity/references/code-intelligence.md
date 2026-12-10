# Code Intelligence

Behavior facts, purity, constants, data contracts and repository surveys —
what the graph alone does not show (branches, comparisons, null checks,
throws, awaits; pure vs impure; magic values; DB schema + serialization keys).

```bash
graphity --repo-root /path/to/repo facts <symbol-or-path>
graphity --repo-root /path/to/repo purity
graphity --repo-root /path/to/repo constants            # every literal + all occurrences
graphity --repo-root /path/to/repo contract             # CREATE TABLE schema + obj['key'] ?? default
graphity --repo-root /path/to/repo suggest-tests <symbol>
graphity --repo-root /path/to/repo similar
graphity --repo-root /path/to/repo features
graphity --repo-root /path/to/repo questions
```

- Use `facts` before rewriting a symbol; `contract` when a change touches
  persisted data or serialized keys.
- `suggest-tests` proposes test targets from the graph; it does not run tests.
- For feature-sized bundles combine with `context-retrieval.md`; for change
  risk combine with `impact-analysis.md`.
