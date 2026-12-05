//! V10: resolver edges carry file-owned provenance and invalidate atomically.
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::resolver::{resolve_workspace, ResolveOptions};
use groundgraph_store::Store;
use std::collections::BTreeSet;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

#[test]
fn resolved_reference_has_scoped_evidence_and_target_deletion_removes_it() {
    let db = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    let targets = tempfile::tempdir().unwrap();
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nSee R09.\n").unwrap();
    std::fs::write(
        targets.path().join("requirements.md"),
        "# R09 Requirement\n\nDefinition.\n",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    for (source, root) in [(A, docs.path()), (B, targets.path())] {
        ingest_structural(&mut store, source, root, &IngestOptions::default()).unwrap();
    }
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    let edge: String = store
        .connection()
        .query_row(
            "SELECT id FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let allowed = BTreeSet::from([A.to_string(), B.to_string()]);
    let evidence = store.support_for_edge_scoped(&edge, &allowed).unwrap();
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].source_id, A);
    assert_eq!(evidence[0].relative_path, "guide.md");
    std::fs::remove_file(targets.path().join("requirements.md")).unwrap();
    ingest_structural(&mut store, B, targets.path(), &IngestOptions::default()).unwrap();
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    assert!(store
        .support_for_edge_scoped(&edge, &allowed)
        .unwrap()
        .is_empty());
    let remaining: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM evidence WHERE id LIKE '%resolver-evidence%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
}
