//! T2.05.A end-to-end: indexed docs + code produce traceability/drift/test
//! selection reports through the workspace registry (scope, views excluded).
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::intelligence::{analyze, IntelRequest, Rules};
use groundgraph_engine::resolver::{resolve_workspace, ResolveOptions};
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;

#[test]
fn indexed_workspace_reports_traceability_drift_and_candidate_tests() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let src = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(src.path().join("src")).unwrap();
    std::fs::write(
        src.path().join("REQ.md"),
        "# R1 Retry policy\n\nThe system backs off using `retry_policy`.\n\n# R2 Audit trail\n\nEvery change is logged.\n",
    )
    .unwrap();
    std::fs::write(
        src.path().join("src/lib.rs"),
        "pub fn retry_policy(n: u32) -> u32 { n * 2 }\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn retry_policy_doubles() { assert_eq!(retry_policy(2), 4); }\n}\n",
    )
    .unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = reg.create_workspace("w", "W").unwrap();
    let s = reg
        .add_source(&ws.id, None, "repo", src.path(), SourceKind::Mixed)
        .unwrap();
    let mut store = Store::open(reg.workspace_db_path(&ws)).unwrap();
    store.migrate().unwrap();
    ingest_structural(&mut store, &s.id, &s.root_path, &IngestOptions::default()).unwrap();
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    store.snapshot_create(&s.id, "baseline", None).unwrap();
    // change the implementation only
    std::fs::write(
        src.path().join("src/lib.rs"),
        "pub fn retry_policy(n: u32) -> u32 { n * 3 }\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn retry_policy_doubles() { assert_eq!(retry_policy(2), 6); }\n}\n",
    )
    .unwrap();
    ingest_structural(&mut store, &s.id, &s.root_path, &IngestOptions::default()).unwrap();
    resolve_workspace(
        &mut store,
        &ResolveOptions {
            force: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    drop(store);
    let rep = analyze(
        &reg,
        &IntelRequest {
            workspace: "w".into(),
            rules: Rules::default(),
            changed_paths: vec!["src/lib.rs".into()],
            drift_baseline: Some("baseline".into()),
            ..Default::default()
        },
    )
    .unwrap();
    eprintln!("{}", serde_json::to_string_pretty(&rep).unwrap());
    assert_eq!(rep.traceability.total, 2);
    assert!(rep.partial && rep.freshness == "unknown");
    let r1 = rep
        .traceability
        .findings
        .iter()
        .find(|f| f.name.as_deref().is_some_and(|n| n.starts_with("R1")))
        .unwrap();
    assert_ne!(r1.status, "missing", "R1 mentions retry_policy: {r1:?}");
    let r2 = rep
        .traceability
        .findings
        .iter()
        .find(|f| f.name.as_deref().is_some_and(|n| n.starts_with("R2")))
        .unwrap();
    assert_eq!(r2.status, "missing");
    let ts = rep.test_selection.unwrap();
    assert!(!ts.candidates.is_empty() || ts.fallback_full_suite);
    assert!(rep
        .drift
        .unwrap()
        .iter()
        .any(|f| f.kind == "implementation_changed"));
}
