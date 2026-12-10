# MCP Integration (stdio)

For AI agents, the graph is also exposed over the
[Model Context Protocol](https://modelcontextprotocol.io) by a separate
binary, `graphity-mcp`, which speaks **MCP over stdio** (the standard
local-server transport — not SSE/HTTP). It reads its workspace from the repo's
`.graphity.yaml` and never writes to source files.

## Launch

```bash
graphity-mcp --repo-root /path/to/repo
```

Or point any stdio-capable MCP client (Cursor, Claude Desktop, …) at that
command (copyable template: `assets/templates/mcp-client.json`):

```jsonc
{
  "mcpServers": {
    "graphity": {
      "command": "graphity-mcp",
      "args": ["--repo-root", "/path/to/repo"]
    }
  }
}
```

## Tools

`graphity-mcp --repo-root /path/to/repo` (repository mode) advertises:
`search_graph`, `get_subgraph`, `explain_symbol`, `impact`, `dead_code`,
`context_pack`, `check_drift`, `get_relationships`, `get_source_evidence`,
`impact_analysis`, `update_graph` — each with a JSON-Schema `inputSchema`.

`graphity-mcp --graphity` (workspace mode, with `GRAPHITY_HOME`) advertises:
`query_graph`, `list_workspaces`, `list_projects`, `list_sources`,
`get_index_status`; it excludes the legacy repository tools.

`update_graph` is disabled unless `GRAPHITY_MCP_ALLOW_WRITE=1` and
`GRAPHITY_MCP_WRITE_WORKSPACES` lists permitted workspace UUIDs.
`query_graph` searches one registered Graphity workspace and reports freshness
and coverage warnings. Business-logic candidates are exposed through
`context_pack` / `explain_symbol` (there are no separate candidate tools),
matching the CLI's evidence-then-confirm model (`business-candidates.md`).

## Agent policy

- Make sure the target repo has run `graphity init` and `graphity index`
  before relying on MCP results (`indexing.md`).
- Start with `search_graph` for symbols, concepts, and snippets; then use
  `explain_symbol`, `get_subgraph`, or `context_pack` for deeper context.
- For current uncommitted tracked changes, call `impact` with `worktree: true`
  instead of requiring a throwaway commit.
- Use `check_drift` after docs, requirements, tests, or public API changes.
- Do not fall back to grep or broad file scans to re-prove results already
  returned by Graphity; read source only when the graph result is stale,
  truncated, or missing a body needed for an edit.

More copyable client configuration and tool-selection guidance lives in
`docs/agent-mcp.md`; server details in `docs/graphity-mcp.md`.
