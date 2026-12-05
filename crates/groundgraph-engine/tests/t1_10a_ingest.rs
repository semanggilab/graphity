//! V10: semantic ingest publishes grounded claim support with its graph batch.
use std::collections::BTreeSet;
use std::time::Duration;

use groundgraph_engine::ingest::{ingest_semantic, IngestOptions};
use groundgraph_engine::semantic_adapter::{
    Policy, ProviderError, SemanticAdapter, SemanticProvider,
};
use groundgraph_store::Store;

const SOURCE: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

struct Frozen;
impl SemanticProvider for Frozen {
    fn id(&self) -> &str {
        "frozen"
    }
    fn model(&self) -> &str {
        "fixture-1"
    }
    fn is_external(&self) -> bool {
        false
    }
    fn complete(&self, _: &str, _: Duration) -> Result<String, ProviderError> {
        Ok(r#"{"concepts":[{"name":"Billing","kind":"concept","quote":"Billing charges invoices.","relations":[{"relation":"depends_on","target":"Invoices"}]},{"name":"Invoices","kind":"concept","quote":"Billing charges invoices."}]}"#.into())
    }
}

#[test]
fn semantic_ingest_publishes_and_invalidates_grounded_support_atomically() {
    let db = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("guide.md"),
        "# Guide\n\nBilling charges invoices.\n",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    let mut adapter = SemanticAdapter::new(Frozen, Policy::new("workspace"));
    let report = ingest_semantic(
        &mut store,
        SOURCE,
        root.path(),
        &IngestOptions::default(),
        &mut adapter,
        "fixture",
    )
    .unwrap();
    assert_eq!(
        report.index.generation, 1,
        "one file update publishes one generation"
    );
    let edge: String = store
        .connection()
        .query_row(
            "SELECT id FROM edge_assertions WHERE indexer='semantic_adapter' AND json_extract(metadata_json,'$.relation')='depends_on'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let scope = BTreeSet::from([SOURCE.to_string()]);
    let support = store.support_for_edge_scoped(&edge, &scope).unwrap();
    assert_eq!(support.len(), 1);
    let certainty: String = store
        .connection()
        .query_row(
            "SELECT certainty FROM edge_assertions WHERE id=?1",
            [&edge],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(certainty, "candidate");
    assert_eq!(support[0].relative_path, "guide.md");
    let again = ingest_semantic(
        &mut store,
        SOURCE,
        root.path(),
        &IngestOptions::default(),
        &mut adapter,
        "fixture",
    )
    .unwrap();
    assert_eq!(again.model_calls, 0);
    assert_eq!(again.index.generation, 1);
    std::fs::remove_file(root.path().join("guide.md")).unwrap();
    ingest_semantic(
        &mut store,
        SOURCE,
        root.path(),
        &IngestOptions::default(),
        &mut adapter,
        "fixture",
    )
    .unwrap();
    assert!(store
        .support_for_edge_scoped(&edge, &scope)
        .unwrap()
        .is_empty());
}
