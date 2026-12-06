# Revision views (branch / worktree) — T2.03

A *revision view* is a Git linked worktree or another checkout of an already
registered source. It is indexed independently and never mixes with the base.

```bash
groundgraph source add-view --workspace w --base backend --name backend-feature \
    --path ../backend-feature --label feature/x
groundgraph ingest --workspace w --source backend-feature --mode structural
groundgraph query  --workspace w --source backend-feature "retry_policy"   # view only
groundgraph query  --workspace w "retry_policy"                            # base only
groundgraph source views --workspace w
groundgraph source switch-view --workspace w --view backend-feature --label release/2
groundgraph ingest --workspace w --source backend-feature --mode structural  # reconcile
groundgraph source remove-view --workspace w --view backend-feature --yes
```

- `kind` is `git-worktree` only when verified from `.git` files (no Git process is
  run); forged or foreign `.git` files are rejected; otherwise `checkout`.
- Default queries and MCP scope exclude views; select a view with `--source`.
- `remove-view` purges only the view's graph data and registry row.
- Limits: shared documents are not linked into views; each view stores a full
  index (no overlay deduplication yet). See ADR-0003.
