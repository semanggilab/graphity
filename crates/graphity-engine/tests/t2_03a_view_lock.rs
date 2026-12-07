//! T2.03.A: all views of a workspace share one graph database and therefore one
//! writer lock; a second writer fails closed (never interleaves), then succeeds.
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_store::WriterLock;
use groundgraph_store::{Store, StoreError};

const BASE: &str = "11111111-1111-4111-8111-111111111111";
const VIEW: &str = "22222222-2222-4222-8222-222222222222";

#[test]
fn views_share_the_workspace_writer_lock() {
    let d = tempfile::tempdir().unwrap();
    let (r1, r2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(r1.path().join("a.md"), "# A\n\nlegacy text\n").unwrap();
    std::fs::write(r2.path().join("a.md"), "# A\n\nmodern text\n").unwrap();
    let db = d.path().join("g.sqlite");
    let mut s = Store::open(&db).unwrap();
    s.migrate().unwrap();
    ingest_structural(&mut s, BASE, r1.path(), &IngestOptions::default()).unwrap();
    let held = WriterLock::try_acquire(&db).unwrap();
    let err = ingest_structural(&mut s, VIEW, r2.path(), &IngestOptions::default()).unwrap_err();
    assert!(
        err.downcast_ref::<StoreError>()
            .is_some_and(|e| matches!(e, StoreError::WriterBusy(_))),
        "{err:?}"
    );
    drop(held);
    ingest_structural(&mut s, VIEW, r2.path(), &IngestOptions::default()).unwrap();
    // each source keeps its own content: no cross-contamination
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT COUNT(DISTINCT source_id) FROM nodes WHERE source_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
}
