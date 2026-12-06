use assert_cmd::Command;

#[test]
fn workspace_query_is_discoverable_and_requires_workspace() {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .args(["query", "--help"])
        .assert()
        .success();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .args(["query", "needle"])
        .assert()
        .failure();
}

#[test]
fn query_reports_indexed_results_and_unknown_freshness_as_partial() {
    use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
    use groundgraph_store::registry::{Registry, SourceKind};
    use groundgraph_store::Store;
    let home = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nquartz sentinel\n").unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("primary", "Primary").unwrap();
    let source = registry
        .add_source(&ws.id, None, "docs", docs.path(), SourceKind::Documentation)
        .unwrap();
    let mut store = Store::open(registry.workspace_db_path(&ws)).unwrap();
    store.migrate().unwrap();
    ingest_structural(
        &mut store,
        &source.id,
        &source.root_path,
        &IngestOptions::default(),
    )
    .unwrap();
    let result = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["query", "--workspace", "primary", "quartz sentinel"])
        .assert()
        .code(4);
    let value: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(value["freshness"], "unknown");
    assert_eq!(value["partial"], true);
    assert_eq!(value["results"][0]["source_id"], source.id);
    let verified = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args([
            "query",
            "--workspace",
            "primary",
            "--verify-freshness",
            "quartz sentinel",
        ])
        .assert()
        .success();
    let value: serde_json::Value = serde_json::from_slice(&verified.get_output().stdout).unwrap();
    assert_eq!(value["freshness"], "current");
    assert_eq!(value["coverage"]["checked_files"], 1);
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["query", "--workspace", "missing", "quartz"])
        .assert()
        .code(2);
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["query", "--workspace", "primary", "--limit", "0", "quartz"])
        .assert()
        .code(2);
}
