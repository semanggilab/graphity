# Workspace-scoped Graphity MCP tools

Start `groundgraph-mcp --graphity` with `GRAPHITY_HOME` set to the local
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
