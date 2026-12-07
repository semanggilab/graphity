//! T2.03.B: MCP `update_graph` must resolve revision views in isolation, like the CLI.
use assert_cmd::Command;
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

#[test]
fn mcp_update_graph_does_not_cross_resolve_base_and_view() {
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for d in [a.path(), b.path()] {
        std::fs::write(d.join("guide.md"), "# Guide\n\nSee R09.\n").unwrap();
        std::fs::write(d.join("req.md"), "# R09 Relationship\n\nDefinition.\n").unwrap();
    }
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", a.path(), SourceKind::Documentation)
        .unwrap();
    let (view, _) = reg
        .add_view(&ws.id, "base", "feat", b.path(), "feat")
        .unwrap();
    let mut st = Store::open(reg.workspace_db_path(&ws)).unwrap();
    st.migrate().unwrap();
    drop(st);

    let input = format!(
        "{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"update_graph","arguments":{"workspace":"w"}}})
    );
    Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env("GRAPHITY_MCP_WRITE_WORKSPACES", &ws.id)
        .write_stdin(input)
        .assert()
        .success();

    let st = Store::open(reg.workspace_db_path(&ws)).unwrap();
    // R09 exists once in the base and once in the view. In isolation each guide
    // resolves to its own copy (0 ambiguous). Mixed resolution makes both ambiguous.
    let ambiguous: i64 = st
        .connection()
        .query_row(
            "SELECT count(*) FROM reference WHERE state='ambiguous'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let cross: i64 = st.connection()
        .query_row(
            "SELECT count(*) FROM edge_assertions e WHERE e.indexer='resolver' AND substr(e.from_id,1,36)<>substr(e.to_id,1,36)",
            [], |r| r.get(0)).unwrap();
    assert_eq!((ambiguous, cross), (0, 0),
        "MCP update_graph resolved base and view {} together (ambiguous={ambiguous}, cross-source edges={cross})", view.id);
}
