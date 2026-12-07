//! V09 verification with synthetic registered projects and isolated repositories.
use assert_cmd::Command;
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;
use serde_json::Value;
use std::path::Path;

fn init_repo(root: &Path) {
    let output = std::process::Command::new("git")
        .args(["init", "--quiet", "--initial-branch=main"])
        .arg(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_status(root: &Path) -> Vec<u8> {
    let output = std::process::Command::new("git")
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

fn ingest(home: &Path, workspace: &str, source: &str) -> Value {
    let output = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args([
            "ingest",
            "--workspace",
            workspace,
            "--source",
            source,
            "--json",
        ])
        .assert()
        .success();
    serde_json::from_slice(&output.get_output().stdout).unwrap()
}

#[test]
fn cross_project_resolution_preserves_ambiguity_and_workspace_isolation() {
    let home = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let duplicate = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    for root in [docs.path(), target.path(), duplicate.path(), foreign.path()] {
        init_repo(root);
    }
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nSee R09.\n").unwrap();
    for root in [target.path(), duplicate.path(), foreign.path()] {
        std::fs::write(
            root.join("requirements.md"),
            "# R09 Relationship\n\nDefinition.\n",
        )
        .unwrap();
    }
    let docs_before = git_status(docs.path());
    let target_before = git_status(target.path());
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    registry.create_workspace("ws", "Primary").unwrap();
    registry.create_workspace("other", "Other").unwrap();
    for project in ["docs", "first", "second"] {
        registry.add_project("ws", project, project).unwrap();
    }
    let doc_source = registry
        .add_source(
            "ws",
            Some("docs"),
            "guide",
            docs.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let target_source = registry
        .add_source(
            "ws",
            Some("first"),
            "requirements",
            target.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let other_source = registry
        .add_source(
            "ws",
            Some("second"),
            "duplicate",
            duplicate.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let foreign_source = registry
        .add_source(
            "other",
            None,
            "foreign",
            foreign.path(),
            SourceKind::Documentation,
        )
        .unwrap();

    assert_eq!(
        ingest(home.path(), "ws", "guide")["references"]["unresolved"],
        1
    );
    assert_eq!(
        ingest(home.path(), "ws", "requirements")["references"]["resolved"],
        1
    );
    assert_eq!(
        ingest(home.path(), "ws", "duplicate")["references"]["ambiguous"],
        1
    );
    let ws = registry.resolve_workspace("ws").unwrap();
    let store = Store::open(registry.workspace_db_path(&ws)).unwrap();
    let allowed = registry
        .list_sources("ws", None)
        .unwrap()
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.id)
        .collect();
    let rows = store
        .reference_rows_scoped(Some("ambiguous"), &allowed)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].from_id.starts_with(&doc_source.id));
    assert!(rows[0].target_id.is_none());
    assert!(rows[0].candidates_json.contains(&target_source.id));
    assert!(rows[0].candidates_json.contains(&other_source.id));
    let edge_count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edge_count, 0);
    drop(store);

    std::fs::remove_file(duplicate.path().join("requirements.md")).unwrap();
    assert_eq!(
        ingest(home.path(), "ws", "duplicate")["references"]["resolved"],
        1
    );
    registry
        .set_source_enabled("ws", "requirements", false)
        .unwrap();
    assert_eq!(
        ingest(home.path(), "ws", "guide")["references"]["unresolved"],
        1
    );
    ingest(home.path(), "other", "foreign");
    let store = Store::open(registry.workspace_db_path(&ws)).unwrap();
    let allowed = registry
        .list_sources("ws", None)
        .unwrap()
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.id)
        .collect();
    let rows = store.reference_rows_scoped(None, &allowed).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].target_id.is_none());
    assert!(!rows[0].candidates_json.contains(&foreign_source.id));
    assert_eq!(git_status(docs.path()), docs_before);
    assert_eq!(git_status(target.path()), target_before);
}
