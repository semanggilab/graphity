//! V11 independent black-box verification with synthetic workspace sources.
use assert_cmd::Command;
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;
use serde_json::Value;
use std::path::Path;

fn query(home: &Path, args: &[&str]) -> Value {
    let output = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(args)
        .assert()
        .code(4);
    serde_json::from_slice(&output.get_output().stdout).unwrap()
}

#[test]
fn workspace_project_source_and_cursor_are_isolated_through_cli() {
    let home = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    for (root, name) in [
        (first.path(), "First"),
        (second.path(), "Second"),
        (shared.path(), "Shared"),
        (foreign.path(), "Foreign"),
    ] {
        std::fs::write(
            root.join("guide.md"),
            format!("# {name}\n\nperidot verification fixture\n"),
        )
        .unwrap();
    }
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let local = registry.create_workspace("local", "Local").unwrap();
    let remote = registry.create_workspace("foreign", "Foreign").unwrap();
    registry.add_project(&local.id, "first", "First").unwrap();
    registry.add_project(&local.id, "second", "Second").unwrap();
    let mut ids = Vec::new();
    for (workspace, project, alias, root) in [
        (&local, Some("first"), "a", first.path()),
        (&local, Some("second"), "b", second.path()),
        (&local, None, "shared", shared.path()),
        (&remote, None, "foreign", foreign.path()),
    ] {
        let source = registry
            .add_source(
                &workspace.id,
                project,
                alias,
                root,
                SourceKind::Documentation,
            )
            .unwrap();
        let mut store =
            Store::open(registry.workspace_db_path_checked(workspace).unwrap()).unwrap();
        store.migrate().unwrap();
        ingest_structural(
            &mut store,
            &source.id,
            &source.root_path,
            &IngestOptions::default(),
        )
        .unwrap();
        ids.push(source.id);
    }
    let all = query(home.path(), &["query", "--workspace", "local", "peridot"]);
    let all_ids: Vec<_> = all["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(all_ids.len(), 3);
    assert!(
        all_ids.contains(&ids[0].as_str())
            && all_ids.contains(&ids[1].as_str())
            && all_ids.contains(&ids[2].as_str())
    );
    assert!(!all_ids.contains(&ids[3].as_str()));
    let project = query(
        home.path(),
        &[
            "query",
            "--workspace",
            "local",
            "--project",
            "first",
            "peridot",
        ],
    );
    let project_ids: Vec<_> = project["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(project_ids.len(), 2);
    assert!(project_ids.contains(&ids[0].as_str()) && project_ids.contains(&ids[2].as_str()));
    let intersection = query(
        home.path(),
        &[
            "query",
            "--workspace",
            "local",
            "--project",
            "first",
            "--source",
            "b",
            "peridot",
        ],
    );
    assert!(intersection["results"].as_array().unwrap().is_empty());
    let page = query(
        home.path(),
        &["query", "--workspace", "local", "--limit", "1", "peridot"],
    );
    let cursor = page["next_cursor"].as_str().unwrap();
    let next = query(
        home.path(),
        &[
            "query",
            "--workspace",
            "local",
            "--limit",
            "1",
            "--cursor",
            cursor,
            "peridot",
        ],
    );
    assert_ne!(page["results"][0]["node_id"], next["results"][0]["node_id"]);
    for args in [
        vec![
            "query",
            "--workspace",
            "local",
            "--source",
            "foreign",
            "peridot",
        ],
        vec![
            "query",
            "--workspace",
            "foreign",
            "--limit",
            "1",
            "--cursor",
            cursor,
            "peridot",
        ],
        vec!["query", "--workspace", "local", "--limit", "0", "peridot"],
    ] {
        Command::cargo_bin("groundgraph")
            .unwrap()
            .env("GRAPHITY_HOME", home.path())
            .args(args)
            .assert()
            .code(2);
    }
    registry.set_source_enabled(&local.id, "b", false).unwrap();
    let disabled = query(home.path(), &["query", "--workspace", "local", "peridot"]);
    assert!(disabled["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["source_id"] != ids[1]));
}
