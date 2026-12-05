//! V10: resolver edges carry file-owned provenance and invalidate atomically.
use groundgraph_core::EvidenceKind;
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::resolver::{resolve_workspace, ResolveOptions};
use groundgraph_store::reconciliation::{ClaimInput, ClaimMethod, EvidenceInput};
use groundgraph_store::Store;
use std::collections::BTreeSet;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const D: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";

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
    let edge_ab: String = store
        .connection()
        .query_row(
            "SELECT id FROM edge_assertions WHERE indexer='resolver' AND from_id LIKE ?1",
            [format!("{A}::%")],
            |r| r.get(0),
        )
        .unwrap();
    let scope_ab = BTreeSet::from([A.to_string(), B.to_string()]);
    let only_a = BTreeSet::from([A.to_string()]);
    resolve_workspace(
        &mut store,
        &ResolveOptions {
            allowed_sources: Some(only_a.clone()),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        store
            .support_for_edge_scoped(&edge_ab, &scope_ab)
            .unwrap()
            .len(),
        1,
        "a hidden target must not cause the broader edge to be deleted"
    );
    let narrowed = store.reference_rows_scoped(None, &only_a).unwrap();
    let row = narrowed.iter().find(|r| r.mention == "R09").unwrap();
    assert_eq!(row.state, "unresolved");
    assert!(row.target_id.is_none());
    assert!(!row.candidates_json.contains(B));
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

#[test]
fn resolver_refresh_preserves_independent_support_from_another_source() {
    let db = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    let targets = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nSee R09.\n").unwrap();
    std::fs::write(
        targets.path().join("requirements.md"),
        "# R09 Requirement\n\nDefinition.\n",
    )
    .unwrap();
    let body = "# Independent\n\nCorroborating document.\n";
    std::fs::write(support.path().join("support.md"), body).unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    for (source, root) in [(A, docs.path()), (B, targets.path()), (C, support.path())] {
        ingest_structural(&mut store, source, root, &IngestOptions::default()).unwrap();
    }
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    let (edge, subject, target): (String, String, String) = store
        .connection()
        .query_row(
            "SELECT id,from_id,to_id FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let claim = ClaimInput {
        subject_id: subject,
        edge_id: Some(edge.clone()),
        predicate: "references".into(),
        value_json: serde_json::json!(target).to_string(),
        scope: "workspace".into(),
        unit: None,
        revision: None,
        method: ClaimMethod::Explicit,
    };
    let evidence = EvidenceInput {
        id: "independent".into(),
        source_id: C.into(),
        relative_path: "support.md".into(),
        artifact_id: format!("{C}::file::support.md"),
        revision: None,
        locator: "section:independent".into(),
        content_hash: groundgraph_engine::structured_extract::content_hash(body.as_bytes()),
        extractor_version: "fixture-1".into(),
        kind: EvidenceKind::DocSection,
    };
    store.record_claim(&claim, &evidence).unwrap();
    let allowed = BTreeSet::from([A.to_string(), B.to_string(), C.to_string()]);
    assert_eq!(
        store
            .support_for_edge_scoped(&edge, &allowed)
            .unwrap()
            .len(),
        2
    );
    resolve_workspace(
        &mut store,
        &ResolveOptions {
            force: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        store
            .support_for_edge_scoped(&edge, &allowed)
            .unwrap()
            .len(),
        2,
        "refresh must retain independent evidence"
    );
    std::fs::write(
        docs.path().join("guide.md"),
        "# Guide\n\nReference removed.\n",
    )
    .unwrap();
    ingest_structural(&mut store, A, docs.path(), &IngestOptions::default()).unwrap();
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    let remaining = store.support_for_edge_scoped(&edge, &allowed).unwrap();
    assert_eq!(
        remaining.len(),
        1,
        "independent evidence must preserve the edge"
    );
    assert_eq!(remaining[0].source_id, C);
    std::fs::remove_file(support.path().join("support.md")).unwrap();
    ingest_structural(&mut store, C, support.path(), &IngestOptions::default()).unwrap();
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    let count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM edge_assertions WHERE id=?1",
            [&edge],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0, "unsupported derived edge must be removed");
}

#[test]
fn resolver_refresh_does_not_downgrade_a_confirmed_edge() {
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
    store.connection().execute("UPDATE edge_assertions SET certainty='fact', status='confirmed' WHERE indexer='resolver'", []).unwrap();
    resolve_workspace(
        &mut store,
        &ResolveOptions {
            force: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let state: (String, String) = store
        .connection()
        .query_row(
            "SELECT certainty,status FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, ("fact".into(), "confirmed".into()));
}

#[test]
fn scoped_refresh_preserves_other_sources_contributions() {
    let db = tempfile::tempdir().unwrap();
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let three = tempfile::tempdir().unwrap();
    let four = tempfile::tempdir().unwrap();
    for (root, name, content) in [
        (one.path(), "guide.md", "# Guide\n\nSee R09.\n"),
        (two.path(), "req.md", "# R09 Requirement\n\nDefinition.\n"),
        (three.path(), "guide.md", "# Other\n\nSee R10.\n"),
        (four.path(), "req.md", "# R10 Requirement\n\nDefinition.\n"),
    ] {
        std::fs::write(root.join(name), content).unwrap();
    }
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    for (source, root) in [
        (A, one.path()),
        (B, two.path()),
        (C, three.path()),
        (D, four.path()),
    ] {
        ingest_structural(&mut store, source, root, &IngestOptions::default()).unwrap();
    }
    resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    let edge: String = store
        .connection()
        .query_row(
            "SELECT id FROM edge_assertions WHERE indexer='resolver' AND from_id LIKE ?1",
            [format!("{C}::%")],
            |r| r.get(0),
        )
        .unwrap();
    let scope_cd = BTreeSet::from([C.to_string(), D.to_string()]);
    assert_eq!(
        store
            .support_for_edge_scoped(&edge, &scope_cd)
            .unwrap()
            .len(),
        1
    );
    resolve_workspace(
        &mut store,
        &ResolveOptions {
            allowed_sources: Some(BTreeSet::from([A.to_string(), B.to_string()])),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        store
            .support_for_edge_scoped(&edge, &scope_cd)
            .unwrap()
            .len(),
        1,
        "another source's evidence must not be deleted by a restricted refresh"
    );
    let count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM reference WHERE from_id LIKE ?1 AND state='resolved'",
            [format!("{C}::%")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1, "another source's reference state must remain");
}
