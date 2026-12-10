# Context Retrieval

Assemble everything an agent needs for one feature or requirement in a
self-contained pack (symbols, behavior facts, internal/external edges,
constants, data contract, test suggestions):

```bash
graphity --repo-root /path/to/repo feature-pack --path <dir/prefix> --text
graphity --repo-root /path/to/repo feature-pack --requirement REQ-XYZ        # JSON for agent consumption
graphity --repo-root /path/to/repo slice REQ-EXAMPLE-001
graphity --repo-root /path/to/repo context REQ-EXAMPLE-001 --json
```

- `feature-pack` is the entry point for rewrites/ports (`porting.md`); with
  `--requirement` it returns agent-consumable JSON.
- `slice`/`context` scope retrieval to a requirement (`traceability.md`).
- Before editing, combine with `impact-analysis.md`; after the change lands,
  re-index and re-query (`indexing.md`, `freshness.md`).
