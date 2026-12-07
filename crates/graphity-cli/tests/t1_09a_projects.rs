//! V09 across registered projects, including a source disabled after indexing.
use assert_cmd::Command;
use groundgraph_store::registry::{Registry, SourceKind};
use serde_json::Value;

fn ingest(home: &std::path::Path, source: &str) -> Value {
    let output = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(["ingest", "--workspace", "ws", "--source", source, "--json"])
        .assert()
        .success();
    serde_json::from_slice(&output.get_output().stdout).unwrap()
}

#[test]
fn registered_cross_project_reference_excludes_disabled_source() {
    let home = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    let code = tempfile::tempdir().unwrap();
    std::fs::write(
        docs.path().join("guide.md"),
        "# Guide\n\nSee `Billing::charge`.\n",
    )
    .unwrap();
    std::fs::write(
        code.path().join("billing.rs"),
        "pub struct Billing; impl Billing { pub fn charge(&self) {} }",
    )
    .unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    reg.create_workspace("ws", "Workspace").unwrap();
    reg.add_project("ws", "docs-project", "Docs").unwrap();
    reg.add_project("ws", "code-project", "Code").unwrap();
    reg.add_source(
        "ws",
        Some("docs-project"),
        "docs",
        docs.path(),
        SourceKind::Documentation,
    )
    .unwrap();
    let code_source = reg
        .add_source(
            "ws",
            Some("code-project"),
            "code",
            code.path(),
            SourceKind::Code,
        )
        .unwrap();
    ingest(home.path(), "docs");
    let with_code = ingest(home.path(), "code");
    assert_eq!(with_code["references"]["resolved"], 1);
    reg.set_source_enabled("ws", "code", false).unwrap();
    let disabled = ingest(home.path(), "docs");
    assert_eq!(disabled["references"]["resolved"], 0);
    assert_eq!(disabled["references"]["unresolved"], 1);
    let ws = reg.resolve_workspace("ws").unwrap();
    let store = groundgraph_store::Store::open(reg.workspace_db_path(&ws)).unwrap();
    let active = reg
        .list_sources("ws", None)
        .unwrap()
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.id)
        .collect();
    let rows = store.reference_rows_scoped(None, &active).unwrap();
    assert!(rows
        .iter()
        .all(|r| !r.candidates_json.contains(&code_source.id)
            && r.target_id
                .as_ref()
                .is_none_or(|id| !id.starts_with(&code_source.id))));
}
