//! V10: independently owned evidence and conservative contradiction candidates.
use groundgraph_core::{
    ArtifactId, EdgeAssertion, EdgeKind, EdgeSource, EvidenceKind, Node, NodeKind,
};
use groundgraph_store::reconciliation::{
    ClaimContribution, ClaimInput, ClaimMethod, EvidenceInput, ReviewState,
};
use groundgraph_store::{SourceBatch, Store};
use std::collections::BTreeSet;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

fn all_sources() -> BTreeSet<String> {
    BTreeSet::from([A.into(), B.into(), C.into()])
}

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    for (source, path) in [
        (A, "a.md"),
        (B, "b.md"),
        (B, "c.md"),
        (B, "d.md"),
        (C, "context.md"),
    ] {
        let mut file = Node::new(ArtifactId::new(format!("file::{path}")), NodeKind::File);
        file.path = Some(path.into());
        file.content_hash = Some("a".repeat(64));
        let mut nodes = vec![file];
        if source == C {
            nodes.push(Node::new(ArtifactId::new("subject"), NodeKind::DocSection));
            nodes.push(Node::new(ArtifactId::new("target"), NodeKind::DocSection));
        }
        store
            .apply_source_batch(&SourceBatch {
                source_id: source.into(),
                relative_path: path.into(),
                nodes,
                ..Default::default()
            })
            .unwrap();
    }
    let mut edge = EdgeAssertion::declared(
        ArtifactId::new(format!("{C}::subject")),
        ArtifactId::new(format!("{C}::target")),
        EdgeKind::References,
        EdgeSource::Markdown,
    );
    edge.id = ArtifactId::new("edge-1");
    store.upsert_edges_bulk(&[edge]).unwrap();
    (dir, store)
}

fn claim(value: &str, unit: Option<&str>) -> ClaimInput {
    ClaimInput {
        subject_id: format!("{C}::subject"),
        edge_id: Some("edge-1".into()),
        predicate: "timeout".into(),
        value_json: value.into(),
        scope: "production".into(),
        unit: unit.map(str::to_owned),
        revision: Some("revision-1".into()),
        method: ClaimMethod::Explicit,
    }
}

fn evidence(id: &str, source: &str, path: &str) -> EvidenceInput {
    EvidenceInput {
        id: id.into(),
        source_id: source.into(),
        relative_path: path.into(),
        artifact_id: format!("{source}::file::{path}"),
        revision: Some("revision-1".into()),
        locator: "line:1".into(),
        content_hash: "a".repeat(64),
        extractor_version: "fixture-1".into(),
        kind: EvidenceKind::DocSection,
    }
}

#[test]
fn evidence_kind_is_preserved_for_code_provenance() {
    let (_dir, mut store) = store();
    let mut item = evidence("code", A, "a.md");
    item.kind = EvidenceKind::CodeSpan;
    store
        .record_claim(&claim("10", Some("seconds")), &item)
        .unwrap();
    assert_eq!(
        store
            .support_for_edge_scoped("edge-1", &all_sources())
            .unwrap()[0]
            .kind,
        EvidenceKind::CodeSpan
    );
}

#[test]
fn ungrounded_or_foreign_provenance_is_rejected_without_mutation() {
    let (_dir, mut store) = store();
    let initial = store.current_generation().unwrap();
    let mut forged = evidence("forged", A, "a.md");
    forged.content_hash = "b".repeat(64);
    assert!(store
        .record_claim(&claim("10", Some("seconds")), &forged)
        .is_err());
    let mut foreign = evidence("foreign", A, "a.md");
    foreign.artifact_id = format!("{B}::file::b.md");
    assert!(store
        .record_claim(&claim("10", Some("seconds")), &foreign)
        .is_err());
    assert!(store
        .support_for_edge_scoped("edge-1", &all_sources())
        .unwrap()
        .is_empty());
    assert_eq!(store.current_generation().unwrap(), initial);
}

#[test]
fn deleting_one_file_keeps_edge_supported_by_another_source() {
    let (_dir, mut store) = store();
    let c = claim("10", Some("seconds"));
    store
        .record_claim(&c, &evidence("evidence-a", A, "a.md"))
        .unwrap();
    store
        .record_claim(&c, &evidence("evidence-b", B, "b.md"))
        .unwrap();
    assert_eq!(
        store
            .support_for_edge_scoped("edge-1", &all_sources())
            .unwrap()
            .len(),
        2
    );
    store.remove_source_file(A, "a.md").unwrap();
    let remaining = store
        .support_for_edge_scoped("edge-1", &all_sources())
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].source_id, B);
    let edge_count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM edge_assertions WHERE id='edge-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edge_count, 1, "surviving evidence must preserve the edge");
    store.remove_source_file(B, "b.md").unwrap();
    assert!(store
        .support_for_edge_scoped("edge-1", &all_sources())
        .unwrap()
        .is_empty());
}

#[test]
fn contradictions_require_comparable_scope_revision_and_units() {
    let (_dir, mut store) = store();
    store
        .record_claim(&claim("10", Some("seconds")), &evidence("a", A, "a.md"))
        .unwrap();
    store
        .record_claim(&claim("20", Some("seconds")), &evidence("b", B, "b.md"))
        .unwrap();
    store
        .record_claim(
            &claim("30", Some("milliseconds")),
            &evidence("c", B, "c.md"),
        )
        .unwrap();
    store
        .record_claim(&claim("40", None), &evidence("d", B, "d.md"))
        .unwrap();
    let mut other_scope = claim("50", Some("seconds"));
    other_scope.scope = "staging".into();
    store
        .record_claim(&other_scope, &evidence("e", A, "a.md"))
        .unwrap();
    let mut other_revision = claim("60", Some("seconds"));
    other_revision.revision = Some("revision-2".into());
    let mut later_evidence = evidence("f", A, "a.md");
    later_evidence.revision = Some("revision-2".into());
    store
        .record_claim(&other_revision, &later_evidence)
        .unwrap();
    let contradictions = store
        .contradictions_for_scoped(&format!("{C}::subject"), &all_sources())
        .unwrap();
    assert_eq!(contradictions.len(), 1);
    assert_eq!(contradictions[0].unit.as_deref(), Some("seconds"));
    store.remove_source_file(B, "b.md").unwrap();
    assert!(store
        .contradictions_for_scoped(&format!("{C}::subject"), &all_sources())
        .unwrap()
        .is_empty());
}

#[test]
fn opposite_boolean_values_are_contradiction_candidates() {
    let (_dir, mut store) = store();
    store
        .record_claim(&claim("true", Some("boolean")), &evidence("a", A, "a.md"))
        .unwrap();
    store
        .record_claim(&claim("false", Some("boolean")), &evidence("b", B, "b.md"))
        .unwrap();
    assert_eq!(
        store
            .contradictions_for_scoped(&format!("{C}::subject"), &all_sources())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn reviewed_claim_survives_evidence_removal_and_is_not_downgraded_by_inference() {
    let (_dir, mut store) = store();
    let explicit = claim("10", Some("seconds"));
    let ev = evidence("a", A, "a.md");
    store.record_claim(&explicit, &ev).unwrap();
    store
        .review_claim(&explicit, ReviewState::Confirmed, "reviewer")
        .unwrap();
    let mut inferred = explicit.clone();
    inferred.method = ClaimMethod::Inferred;
    store
        .record_claim(&inferred, &evidence("b", B, "b.md"))
        .unwrap();
    assert_eq!(
        store
            .review_for_claim_scoped(&explicit, &all_sources())
            .unwrap()
            .unwrap()
            .state,
        ReviewState::Confirmed
    );
    assert!(store
        .review_for_claim_scoped(&inferred, &all_sources())
        .unwrap()
        .is_none());
    store.remove_source_file(A, "a.md").unwrap();
    assert_eq!(
        store
            .review_for_claim_scoped(&explicit, &all_sources())
            .unwrap()
            .unwrap()
            .state,
        ReviewState::Confirmed
    );
    assert!(store
        .review_claim(&inferred, ReviewState::Rejected, "")
        .is_err());
}

#[test]
fn claim_identity_is_stable_after_source_rebuild() {
    let (_dir, mut store) = store();
    let c = claim("10", Some("seconds"));
    store.record_claim(&c, &evidence("a", A, "a.md")).unwrap();
    let before: String = store
        .connection()
        .query_row("SELECT CAST(id AS TEXT) FROM graph_claim", [], |r| r.get(0))
        .unwrap();
    store.remove_source_file(A, "a.md").unwrap();
    // An unrelated claim must not take the identity of the removed claim.
    store
        .record_claim(&claim("20", Some("seconds")), &evidence("b", B, "b.md"))
        .unwrap();
    let mut file = Node::new(ArtifactId::new("file::a.md"), NodeKind::File);
    file.path = Some("a.md".into());
    file.content_hash = Some("a".repeat(64));
    store
        .apply_source_batch(&SourceBatch {
            source_id: A.into(),
            relative_path: "a.md".into(),
            nodes: vec![file],
            ..Default::default()
        })
        .unwrap();
    store.record_claim(&c, &evidence("a", A, "a.md")).unwrap();
    let after: String = store
        .connection()
        .query_row(
            "SELECT CAST(id AS TEXT) FROM graph_claim WHERE value_json='10'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, after, "a rebuilt claim must retain its identity");
}

#[test]
fn bounded_evidence_lookup_does_not_silently_hide_overflow() {
    let (_dir, mut store) = store();
    let c = claim("10", Some("seconds"));
    for n in 0..1001 {
        store
            .record_claim(&c, &evidence(&format!("e-{n}"), A, "a.md"))
            .unwrap();
    }
    assert!(
        store
            .support_for_edge_scoped("edge-1", &all_sources())
            .is_err(),
        "an incomplete evidence list must not appear complete"
    );
}

#[test]
fn evidence_and_contradictions_are_filtered_before_retrieval() {
    let (_dir, mut store) = store();
    store
        .record_claim(&claim("10", Some("seconds")), &evidence("a", A, "a.md"))
        .unwrap();
    store
        .record_claim(&claim("20", Some("seconds")), &evidence("b", B, "b.md"))
        .unwrap();
    let only_a = BTreeSet::from([A.to_string(), C.to_string()]);
    let all = BTreeSet::from([A.to_string(), B.to_string(), C.to_string()]);
    let support = store.support_for_edge_scoped("edge-1", &only_a).unwrap();
    assert_eq!(support.len(), 1);
    assert_eq!(support[0].source_id, A);
    assert!(store
        .contradictions_for_scoped(&format!("{C}::subject"), &only_a)
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .contradictions_for_scoped(&format!("{C}::subject"), &all)
            .unwrap()
            .len(),
        1
    );
    assert!(store
        .support_for_edge_scoped("edge-1", &BTreeSet::from([A.to_string()]))
        .unwrap()
        .is_empty());
}

#[test]
fn review_is_hidden_when_edge_target_is_outside_allowed_sources() {
    let (_dir, mut store) = store();
    let mut edge = EdgeAssertion::declared(
        ArtifactId::new(format!("{C}::subject")),
        ArtifactId::new(format!("{B}::file::b.md")),
        EdgeKind::References,
        EdgeSource::Markdown,
    );
    edge.id = ArtifactId::new("cross-edge");
    store.upsert_edges_bulk(&[edge]).unwrap();
    let mut c = claim("10", Some("seconds"));
    c.edge_id = Some("cross-edge".into());
    store.record_claim(&c, &evidence("a", A, "a.md")).unwrap();
    store
        .review_claim(&c, ReviewState::Confirmed, "reviewer")
        .unwrap();
    assert!(store
        .review_for_claim_scoped(&c, &all_sources())
        .unwrap()
        .is_some());
    assert!(store
        .review_for_claim_scoped(&c, &BTreeSet::from([A.into(), C.into()]))
        .unwrap()
        .is_none());
}

#[test]
fn mismatched_batch_provenance_rolls_back_graph_and_claims() {
    let (_dir, mut store) = store();
    let generation = store.current_generation().unwrap();
    let mut file = Node::new(ArtifactId::new("file::new.md"), NodeKind::File);
    file.path = Some("new.md".into());
    file.content_hash = Some("a".repeat(64));
    let batch = SourceBatch {
        source_id: A.into(),
        relative_path: "new.md".into(),
        nodes: vec![file],
        claims: vec![ClaimContribution {
            claim: claim("10", Some("seconds")),
            evidence: evidence("wrong", B, "b.md"),
        }],
        ..Default::default()
    };
    assert!(store.apply_source_batch(&batch).is_err());
    let count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM nodes WHERE id=?1",
            [format!("{A}::file::new.md")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(store.current_generation().unwrap(), generation);
}

#[test]
fn duplicate_support_is_idempotent_and_evidence_ids_cannot_be_reassigned() {
    let (_dir, mut store) = store();
    let c = claim("10", Some("seconds"));
    let ev = evidence("same", A, "a.md");
    store.record_claim(&c, &ev).unwrap();
    let generation = store.current_generation().unwrap();
    store.record_claim(&c, &ev).unwrap();
    assert_eq!(store.current_generation().unwrap(), generation);
    assert_eq!(
        store
            .support_for_edge_scoped("edge-1", &all_sources())
            .unwrap()
            .len(),
        1
    );
    let mut conflicting = ev.clone();
    conflicting.locator = "line:99".into();
    assert!(store.record_claim(&c, &conflicting).is_err());
    assert_eq!(store.current_generation().unwrap(), generation);
}

#[test]
fn public_claim_writer_rejects_reserved_resolver_provenance() {
    let (_dir, mut store) = store();
    let mut forged = evidence("resolver-evidence::forged", A, "a.md");
    forged.extractor_version = "resolver-v1".into();
    assert!(store
        .record_claim(&claim("10", Some("seconds")), &forged)
        .is_err());
}
