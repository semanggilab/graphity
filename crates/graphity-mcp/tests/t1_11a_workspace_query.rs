use groundgraph_mcp::server::Server;
use serde_json::{json, Value};

#[test]
fn graphity_mode_excludes_unscoped_legacy_tools() {
    let server = Server::new_graphity(".".into());
    let list: Value = serde_json::from_str(
        &server
            .dispatch(
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "query_graph"));
    assert!(tools.iter().any(|tool| tool["name"] == "search_nodes"));
    assert!(tools.iter().any(|tool| tool["name"] == "get_graph_stats"));
    assert!(!tools.iter().any(|tool| tool["name"] == "search_graph"));
    let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_graph","arguments":{"query":"secret","repo_root":"/"}}});
    let response: Value =
        serde_json::from_str(&server.dispatch(&request.to_string()).unwrap()).unwrap();
    assert_eq!(response["error"]["code"], -32602);
}

#[test]
fn workspace_query_requires_explicit_workspace_and_query() {
    let server = Server::new_graphity(".".into());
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
fn registry_tools_are_advertised_and_require_workspace_scope() {
    let server = Server::new_graphity(".".into());
    let list: Value = serde_json::from_str(
        &server
            .dispatch(
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    for name in [
        "list_workspaces",
        "list_projects",
        "list_sources",
        "get_relationships",
        "get_index_status",
        "get_source_evidence",
        "impact_analysis",
        "update_graph",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    for name in [
        "list_projects",
        "list_sources",
        "get_relationships",
        "get_index_status",
        "get_source_evidence",
        "impact_analysis",
        "update_graph",
    ] {
        let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":{}}});
        let response: Value =
            serde_json::from_str(&server.dispatch(&request.to_string()).unwrap()).unwrap();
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
    let request = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query_graph","arguments":{"workspace":"one","query":"quartz sentinel","limit":1.0,"max_depth":0.0}}});
    let result = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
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
    let node_id = payload["results"][0]["node_id"].as_str().unwrap();
    let source_id = payload["results"][0]["source_id"].as_str().unwrap();
    let evidence_id = format!("{source_id}::proof");
    let graph = Store::open(registry.workspace_db_path(&one)).unwrap();
    graph.connection().execute("INSERT INTO evidence(id,artifact_id,kind,path,metadata_json,source_id) VALUES(?1,?2,'doc_section','a.md','{\"locator\":\"line:1\"}',?3)", [evidence_id.as_str(), node_id, source_id]).unwrap();
    let relationship = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_relationships","arguments":{"workspace":"two","node_id":node_id}}});
    let status = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_index_status","arguments":{"workspace":"one"}}});
    let visible = json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"get_source_evidence","arguments":{"workspace":"one","evidence_id":evidence_id}}});
    let forbidden = json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_source_evidence","arguments":{"workspace":"two","evidence_id":evidence_id}}});
    let impact = json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"impact_analysis","arguments":{"workspace":"one","paths":["a.md"]}}});
    let search = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"search_nodes","arguments":{"workspace":"one","query":"quartz sentinel","max_depth":0}}});
    let stats_one = json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"get_graph_stats","arguments":{"workspace":"one"}}});
    let stats_two = json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"get_graph_stats","arguments":{"workspace":"two"}}});
    let stats_foreign = json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"get_graph_stats","arguments":{"workspace":"two","source":source_id}}});
    let result = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .write_stdin(format!(
            "{relationship}\n{status}\n{visible}\n{forbidden}\n{impact}\n{search}\n{stats_one}\n{stats_two}\n{stats_foreign}\n"
        ))
        .assert()
        .success();
    let text = std::str::from_utf8(&result.get_output().stdout).unwrap();
    let responses: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let hidden: Value = serde_json::from_str(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert!(hidden["results"].as_array().unwrap().is_empty());
    assert!(hidden["edges"].as_array().unwrap().is_empty());
    let status: Value = serde_json::from_str(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(status["workspace_id"], one.id);
    assert_eq!(status["partial"], true);
    let evidence: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["evidence"]["relative_path"], "a.md");
    let hidden_evidence: Value = serde_json::from_str(
        responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert!(hidden_evidence["evidence"].is_null());
    let impact: Value = serde_json::from_str(
        responses[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(impact["workspace_id"], one.id);
    assert_eq!(impact["partial"], true);
    assert!(!impact["candidates"].as_array().unwrap().is_empty());
    let decode = |i: usize| -> Value {
        serde_json::from_str(
            responses[i]["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    let search = decode(5);
    assert_eq!(search["results"][0]["name"], "Alpha");
    let stats_one = decode(6);
    let stats_two = decode(7);
    assert_eq!(stats_one["workspace_id"], one.id);
    assert_eq!(stats_two["workspace_id"], two.id);
    assert_eq!(stats_one["evidence_count"], 1);
    assert_eq!(stats_two["evidence_count"], 0);
    assert!(stats_one["node_count"].as_i64().unwrap() > 0);
    assert!(stats_one["partial"].as_bool().unwrap());
    assert_eq!(responses[8]["result"]["isError"], true);
    assert!(impact["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["source_id"] == source_id));
}

#[test]
fn registry_source_listing_is_workspace_and_project_scoped() {
    use assert_cmd::Command;
    use groundgraph_store::registry::{Registry, SourceKind};
    let home = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    registry.create_workspace("one", "One").unwrap();
    registry.create_workspace("two", "Two").unwrap();
    registry.add_project("one", "project", "Project").unwrap();
    let owned = registry
        .add_source(
            "one",
            Some("project"),
            "owned",
            a.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let shared = registry
        .add_source(
            "one",
            None,
            "shared",
            shared.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let foreign = registry
        .add_source(
            "two",
            None,
            "foreign",
            other.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list_sources","arguments":{"workspace":"one","project":"project"}}});
    let result = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let envelope: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let payload: Value =
        serde_json::from_str(envelope["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let ids: Vec<_> = payload["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&owned.id.as_str()));
    assert!(ids.contains(&shared.id.as_str()));
    assert!(!ids.contains(&foreign.id.as_str()));
    assert_eq!(payload["truncated"], false);
}

#[test]
fn mcp_update_requires_separate_write_authority() {
    use assert_cmd::Command;
    use groundgraph_store::registry::{Registry, SourceKind};
    let home = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    std::fs::write(docs.path().join("guide.md"), "# Fixture\n\nquartz update\n").unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("one", "One").unwrap();
    registry
        .add_source("one", None, "docs", docs.path(), SourceKind::Documentation)
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"update_graph","arguments":{"workspace":"one","source":"docs"}}});
    let denied = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env_remove("GRAPHITY_MCP_ALLOW_WRITE")
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&denied.get_output().stdout).unwrap();
    assert_eq!(response["result"]["isError"], true);
    assert!(!registry.workspace_db_path(&ws).exists());
    let unlisted = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env_remove("GRAPHITY_MCP_WRITE_WORKSPACES")
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&unlisted.get_output().stdout).unwrap();
    assert_eq!(response["result"]["isError"], true);
    assert!(!registry.workspace_db_path(&ws).exists());
    let allowed = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env("GRAPHITY_MCP_WRITE_WORKSPACES", &ws.id)
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&allowed.get_output().stdout).unwrap();
    let payload: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["workspace_id"], ws.id);
    assert!(payload["generation"].as_i64().unwrap() > 0);
    assert!(registry.workspace_db_path(&ws).is_file());
    assert_eq!(
        std::fs::read_to_string(docs.path().join("guide.md")).unwrap(),
        "# Fixture\n\nquartz update\n"
    );
}

#[cfg(unix)]
#[test]
fn mcp_update_rejects_a_replaced_source_root_symlink() {
    use assert_cmd::Command;
    use groundgraph_store::registry::{Registry, SourceKind};
    use std::os::unix::fs::symlink;
    let home = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let root = parent.path().join("source");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(foreign.path().join("secret.md"), "# private\n").unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("one", "One").unwrap();
    registry
        .add_source("one", None, "docs", &root, SourceKind::Documentation)
        .unwrap();
    std::fs::rename(&root, parent.path().join("old-source")).unwrap();
    symlink(foreign.path(), &root).unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"update_graph","arguments":{"workspace":"one","source":"docs"}}});
    let result = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env("GRAPHITY_MCP_WRITE_WORKSPACES", &ws.id)
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(response["result"]["isError"], true);
    assert!(!registry.workspace_db_path(&ws).exists());
}

#[test]
fn mcp_update_workspace_indexes_all_enabled_sources_with_write_authority() {
    use assert_cmd::Command;
    use groundgraph_store::registry::{Registry, SourceKind};
    use groundgraph_store::Store;
    let home = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    std::fs::write(a.path().join("a.md"), "# Alpha\n\nquartz\n").unwrap();
    std::fs::write(b.path().join("b.md"), "# Beta\n\nquartz\n").unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("one", "One").unwrap();
    let first = registry
        .add_source("one", None, "a", a.path(), SourceKind::Documentation)
        .unwrap();
    let second = registry
        .add_source("one", None, "b", b.path(), SourceKind::Documentation)
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"update_graph","arguments":{"workspace":"one"}}});
    let result = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env("GRAPHITY_MCP_WRITE_WORKSPACES", &ws.id)
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let payload: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let ids: Vec<_> = payload["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["source_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&first.id.as_str()));
    assert!(ids.contains(&second.id.as_str()));
    let graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    for source in [first, second] {
        let count: i64 = graph
            .connection()
            .query_row(
                "SELECT count(*) FROM nodes WHERE source_id=?1",
                [&source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(count > 0);
    }
}

#[test]
fn mcp_update_project_and_source_filters_intersect() {
    use assert_cmd::Command;
    use groundgraph_store::registry::{Registry, SourceKind};
    use groundgraph_store::Store;
    let home = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    for root in [a.path(), b.path(), shared.path()] {
        std::fs::write(root.join("fixture.md"), "# Fixture\n\nquartz\n").unwrap();
    }
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("one", "One").unwrap();
    registry.add_project("one", "first", "First").unwrap();
    registry.add_project("one", "second", "Second").unwrap();
    let first = registry
        .add_source(
            "one",
            Some("first"),
            "a",
            a.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let second = registry
        .add_source(
            "one",
            Some("second"),
            "b",
            b.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let shared = registry
        .add_source(
            "one",
            None,
            "shared",
            shared.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"update_graph","arguments":{"workspace":"one","project":"first"}}});
    let output = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env("GRAPHITY_MCP_WRITE_WORKSPACES", &ws.id)
        .write_stdin(format!("{request}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    let payload: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let ids: Vec<_> = payload["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["source_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&first.id.as_str()));
    assert!(ids.contains(&shared.id.as_str()));
    assert!(!ids.contains(&second.id.as_str()));
    let graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    let generation = graph.current_generation().unwrap();
    let rejected = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"update_graph","arguments":{"workspace":"one","project":"first","source":"b"}}});
    let output = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env("GRAPHITY_MCP_ALLOW_WRITE", "1")
        .env("GRAPHITY_MCP_WRITE_WORKSPACES", &ws.id)
        .write_stdin(format!("{rejected}\n"))
        .assert()
        .success();
    let response: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(graph.current_generation().unwrap(), generation);
    let absent: i64 = graph
        .connection()
        .query_row(
            "SELECT count(*) FROM nodes WHERE source_id=?1",
            [&second.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(absent, 0);
}
