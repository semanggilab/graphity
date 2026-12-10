# Query and Code Search

## Graph search (locate symbols, methods, references)

```bash
graphity --repo-root /path/to/repo search "selectCraftTree"
graphity --repo-root /path/to/repo search "purchase pro" --format html
graphity --repo-root /path/to/repo search --code "<symbol-or-call>" --json
```

- Search HTML defaults to `.graphity/export/search-<query>.html` unless
  `--output` is passed.
- Prefer search HTML for large repositories: it opens on a ranked result list
  plus a small focus graph instead of a full graph dump.

## Endpoint → whole graph (`trace`)

`search` returns a 1-hop union and `graph --view focus` returns
focus+descendants+1-hop — both are intentionally **shallow**. To get the
**entire downstream chain behind an interface/endpoint** (controller → service
→ impl → mapper → SQL → table, plus external Feign boundaries), use `trace`:

```bash
graphity --repo-root /path/to/repo trace "selectCraftTree" --depth 14
graphity --repo-root /path/to/repo trace "selectCraftTree" --json   # for agents
```

- `trace` does a bounded forward transitive closure along
  `calls / declares_implementation / references / persists_to /
  reads_provider / navigates_to / …`, groups nodes by layer
  (controller/service/service_impl/mapper/sql/table/other) and reports the
  distinct **tables** the endpoint ultimately touches. It is the main command
  for porting/impact questions ("what does this endpoint really pull in?").
- Reaching the data layer relies on edge families stitched by `schema-index`
  (`indexing.md`):
  - `mapper-interface method --references--> SqlMapperStmt` (MyBatis
    statement), `SqlMapperStmt --persists_to--> DbTable` (table names parsed
    from the SQL);
  - `interface method --declares_implementation--> impl method` — both the
    dominant `<Name>Service` ↔ `<Name>ServiceImpl` **and** the legacy
    `I<Name>` ↔ `<Name>Impl` conventions, so traversal descends through
    interface dispatch instead of dead-ending at the declaration;
  - `callable --persists_to--> DbTable` for **inline SQL** — any non-Java
    method/function whose body embeds SQL string literals referencing a known
    table (Go/Dart/TS/Python/Rust/…). A table edge is only emitted when the
    parsed name matches an existing `DbTable`, so it cannot invent tables.

## When to read source anyway

Graph First, Source Verified: read the source file when a graph result is
stale, truncated, or missing a body you need for an edit, or to validate
behavior the graph does not model.
