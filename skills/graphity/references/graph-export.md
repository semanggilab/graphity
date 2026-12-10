# Graph Export and Visualization

```bash
graphity --repo-root /path/to/repo graph --format html --view code
graphity --repo-root /path/to/repo graph --format html --view business
graphity --repo-root /path/to/repo graph --format json --view business --pretty
graphity --repo-root /path/to/repo graph-diff <base.db> <head.db>   # snapshot diff (CI artefacts)
```

- Default HTML output is `.graphity/export/graph.html` unless `--out` is
  passed.
- Search-result HTML: `query.md`. Snapshot diffing pairs with
  `history.md`.
- Visualization projects authoritative data only; it does not create separate
  SQL export rules or recompute approval results. Filters and capacity limits
  must stay visible.
