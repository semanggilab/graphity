use groundgraph_mcp::server::Server;
use serde_json::{json, Value};

#[test]
fn workspace_query_requires_explicit_workspace_and_query() {
    let server = Server::new(".".into());
    let list: Value = serde_json::from_str(
        &server
            .dispatch(
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "query_graph"));
    let response: Value = serde_json::from_str(&server.dispatch(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"query_graph","arguments":{"query":"needle"}}}).to_string()).unwrap()).unwrap();
    assert_eq!(response["error"]["code"], -32602);
    for arguments in [
        json!({"workspace":"one","query":"needle","limit":101}),
        json!({"workspace":"","query":"needle"}),
    ] {
        let raw = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query_graph","arguments":arguments}}).to_string();
        let response: Value = serde_json::from_str(&server.dispatch(&raw).unwrap()).unwrap();
        assert_eq!(response["error"]["code"], -32602);
    }
}

#[test]
fn mcp_query_returns_only_the_requested_workspace() {
    use assert_cmd::Command;
    use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
    use groundgraph_store::registry::{Registry, SourceKind};
    use groundgraph_store::Store;

    let home = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    std::fs::write(a.path().join("a.md"), "# Alpha\n\nquartz sentinel\n").unwrap();
    std::fs::write(b.path().join("b.md"), "# Foreign\n\nquartz sentinel\n").unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let one = registry.create_workspace("one", "One").unwrap();
    let two = registry.create_workspace("two", "Two").unwrap();
    for (workspace, root, alias) in [(&one, a.path(), "a"), (&two, b.path(), "b")] {
        let source = registry
            .add_source(&workspace.id, None, alias, root, SourceKind::Documentation)
            .unwrap();
        let mut store = Store::open(registry.workspace_db_path(workspace)).unwrap();
        store.migrate().unwrap();
        ingest_structural(
            &mut store,
            &source.id,
            &source.root_path,
            &IngestOptions::default(),
        )
        .unwrap();
    }
    let request = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query_graph","arguments":{"workspace":"one","query":"quartz sentinel"}}});
    let result = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let envelope: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let payload: Value =
        serde_json::from_str(envelope["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["workspace_id"], one.id);
    assert_eq!(payload["results"].as_array().unwrap().len(), 1);
    assert_eq!(payload["results"][0]["name"], "Alpha");
    assert_eq!(payload["partial"], true);
}
