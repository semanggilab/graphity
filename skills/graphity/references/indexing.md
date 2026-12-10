# Indexing

Repository-mode indexing turns source files into the graph under `.graphity/`.
Initialize before the first index; re-index after edits (incrementally).

## Initialize

```bash
graphity --repo-root /path/to/repo init
```

- `init` auto-detects **every** first-party language in the repo and writes
  one entry per language under `languages:` (zero-dep tree-sitter backend,
  `enrichment.lsp: false`).
- Monorepo-aware: a repo with `backend/` (Go) + `apps/foo` (Flutter/Dart) +
  `apps/bar` (Swift) + a TS admin web gets `dart` + `go` + `swift` +
  `typescript`, each scoped to its source roots.
- Flutter/RN/desktop platform-embedding dirs (`android/`, `ios/`, `macos/`,
  `windows/`, `linux/`) are ignored during detection, so generated glue
  (`GeneratedPluginRegistrant.java`, `AppDelegate.swift`) and nested
  `build.gradle` never elect a phantom language.
- After `init`, sanity-check the generated `languages:` list matches what you
  expect; add/trim entries by hand for unusual layouts.

## Index facts (code + docs + schema)

```bash
graphity --repo-root /path/to/repo index          # also folds in schema (tables + mapper SQL)
graphity --repo-root /path/to/repo schema-index    # CREATE TABLE + @TableName/@Table -> DbTable; MyBatis statements -> SqlMapperStmt
```

- `index` reports counts (files / symbols / edges / tables / mapper
  statements). If a Dart analyzer sidecar is available, confirm whether output
  says `resolver=dart_analyzer`; otherwise report the fallback reason.
- For Java/MyBatis repos, `schema-index` also indexes mapper XML statements as
  `SqlMapperStmt` nodes (name = statement id = the mapper-interface method;
  raw SQL kept in metadata). This makes the query SQL searchable via the
  graph, so a port can read query semantics with `search <methodName>` instead
  of grepping XML.
- These nodes are deliberately excluded from `graph-equiv` (a target without
  MyBatis should not be penalised); see `porting.md`.
- Decide whether a re-index is needed via `freshness.md`; avoid redundant
  indexing within a task.
