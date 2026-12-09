# Workspace-scoped Graphity MCP tools

Start `graphity-mcp --graphity` with `GRAPHITY_HOME` set to the local
registry home. Graphity mode excludes the legacy repository-scoped tools.
`query_graph` and `search_nodes` accept a workspace, query, optional project and
source, and bounded result/depth limits. They share the same query service and
support the optional `verify_freshness` boolean.

`get_graph_stats` requires a workspace and accepts optional project and source
filters. It reports the generation and counts of visible nodes, relationships,
and evidence. Relationship endpoints and ownership/evidence must be within the
requested scope. Counts describe indexed state, not complete source coverage or
verified claims; freshness is `unknown` unless known stale and `partial` remains
true. `get_index_status` reports the index state without counts. Unknown or
foreign source and project selectors fail closed.

`update_graph` requires explicit server-side write authorization. Consult the
main README for its environment settings and other supported tools.
# Skill installation

In workspace mode (`graphity-mcp --graphity`), `install_skill` installs the
bundled Graphity skill into the server user's home directory. Set
`GRAPHITY_MCP_ALLOW_SKILL_INSTALL=1` in the server environment to authorize
this tool. This authority is separate from graph updates. With the variable
unset, calls fail without writing files.

Call `install_skill` with `{"agent":"codex"}`. The supported agents are
`codex`, `claude`, `kilo`, `opencode`, and `agents`. The `agents` target uses
`~/.agents/skills/graphity`. Add `"dry_run":true` to inspect the
destination. The tool preserves existing customized skill files. The installed
skill uses the Graphity CLI by default, and can use a configured MCP server
when requested.
