//! Regression for the 2026-12-10 ingest hang: replacing a fulltext row ran
//! `DELETE FROM node_fts WHERE node_id=?`, but `node_id` is an FTS5 UNINDEXED
//! column, so every replacement full-scanned the whole FTS index. On a
//! workspace with ~165k FTS rows and thousands of re-applied files this burned
//! CPU for hours inside `apply_source_batch_unlocked` (`sample` showed
//! fts5NextMethod, WAL frozen, nothing committing). The fix maps node_id to
//! its FTS rowid (`fts_document`, migration 14) and deletes by rowid.
use graphity_core::{ArtifactId, Node, NodeKind};
use graphity_store::{FulltextRow, SourceBatch, Store};

const SRC: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    (dir, store)
}

fn doc_body(path: &str, body: &str) -> SourceBatch {
    let mut node = Node::new(
        ArtifactId::new(format!("docsec::{path}")),
        NodeKind::DocSection,
    );
    node.path = Some(path.into());
    SourceBatch {
        source_id: SRC.into(),
        relative_path: path.into(),
        nodes: vec![node],
        fulltext: vec![FulltextRow {
            node_id: format!("docsec::{path}"),
            body: body.into(),
        }],
        ..Default::default()
    }
}

/// The core regression: many one-row replacements over a large FTS index must
/// stay linear in the number of replacements, not rescan the index per row.
/// Before the fix this took minutes (a full FTS scan per replacement); after
/// it the whole loop is well under a second at this scale.
#[test]
fn replacing_fulltext_rows_is_not_quadratic_in_index_size() {
    let (_dir, mut store) = store();
    let seed: Vec<FulltextRow> = (0..120_000)
        .map(|i| FulltextRow {
            node_id: format!("docsec::seed{i}.md"),
            body: format!("alpha beta gamma delta token{i} shared vocabulary padding"),
        })
        .collect();
    store.rebuild_fulltext(&seed).unwrap();

    let start = std::time::Instant::now();
    for i in 0..600 {
        store
            .apply_source_batch(&doc_body(
                &format!("f{i}.md"),
                &format!("refreshed content token{i}"),
            ))
            .unwrap();
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(7),
        "600 one-row replacements over a 120k-row FTS took {elapsed:?} — \
         FTS deletion is scanning the index again"
    );
}

/// Replacing a document's body must update what search returns and keep
/// exactly one FTS row and one mapping row per node.
#[test]
fn fulltext_replacement_updates_bodies_and_keeps_one_row_per_node() {
    let (_dir, mut store) = store();
    store
        .apply_source_batch(&doc_body("a.md", "zorblat quux waterfall"))
        .unwrap();
    let hits = store.fulltext_match("zorblat", 10).unwrap();
    assert_eq!(hits.len(), 1);

    store
        .apply_source_batch(&doc_body("a.md", "frobnicate widget"))
        .unwrap();
    assert!(store.fulltext_match("zorblat", 10).unwrap().is_empty());
    let hits = store.fulltext_match("frobnicate", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].node_id.ends_with("docsec::a.md"));

    let (fts_rows, mapped): (i64, i64) = store
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM node_fts), (SELECT COUNT(*) FROM fts_document)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(fts_rows, 1);
    assert_eq!(mapped, 1);
}

/// Removing a file (empty re-apply of the same path) must drop its FTS row and
/// mapping entry via GC; the orphan sweep must also clean a mapping row whose
/// node is gone, and never leave ghosts searchable.
#[test]
fn gc_and_sweep_keep_fts_and_mapping_consistent() {
    let (_dir, mut store) = store();
    store
        .apply_source_batch(&doc_body("gone.md", "vanishing words here"))
        .unwrap();

    let empty = SourceBatch {
        source_id: SRC.into(),
        relative_path: "gone.md".into(),
        ..Default::default()
    };
    store.apply_source_batch(&empty).unwrap();
    let (fts_rows, mapped): (i64, i64) = store
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM node_fts), (SELECT COUNT(*) FROM fts_document)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(fts_rows, 0, "GC must remove the file's FTS row");
    assert_eq!(mapped, 0, "GC must remove the mapping entry");
    assert!(store.fulltext_match("vanishing", 10).unwrap().is_empty());

    // A mapping row for a node that does not exist is swept by sweep_orphans,
    // while rows whose node still exists survive the sweep untouched.
    store
        .apply_source_batch(&doc_body("keep.md", "kept body"))
        .unwrap();
    store
        .connection()
        .execute(
            "INSERT INTO fts_document (node_id, fts_rowid) VALUES ('docsec::ghost.md', 424242)",
            [],
        )
        .unwrap();
    let swept = store.sweep_orphans().unwrap();
    assert!(swept >= 1, "ghost mapping/fts rows must be swept");
    let (fts_rows, mapped): (i64, i64) = store
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM node_fts), (SELECT COUNT(*) FROM fts_document)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(fts_rows, 1);
    assert_eq!(mapped, 1);
    assert!(store.fulltext_match("kept", 10).unwrap().len() == 1);
}

/// The wholesale rebuild path must repopulate the mapping, not just the FTS.
#[test]
fn rebuild_fulltext_rebuilds_the_mapping() {
    let (_dir, mut store) = store();
    store
        .rebuild_fulltext(&[
            FulltextRow {
                node_id: "docsec::x.md".into(),
                body: "first round alpha".into(),
            },
            FulltextRow {
                node_id: "docsec::y.md".into(),
                body: "first round beta".into(),
            },
        ])
        .unwrap();
    let mapped: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM fts_document", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mapped, 2);

    store
        .rebuild_fulltext(&[FulltextRow {
            node_id: "docsec::x.md".into(),
            body: "second round gamma".into(),
        }])
        .unwrap();
    assert!(store.fulltext_match("beta", 10).unwrap().is_empty());
    let hits = store.fulltext_match("gamma", 10).unwrap();
    assert_eq!(hits.len(), 1);
    let (fts_rows, mapped): (i64, i64) = store
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM node_fts), (SELECT COUNT(*) FROM fts_document)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(fts_rows, 1);
    assert_eq!(mapped, 1);
}

/// Snapshot materialization loads node_fts rows with fresh rowids, so the
/// destination's mapping must be rebuilt from what was actually inserted.
#[test]
fn snapshot_materialization_rebuilds_fts_mapping() {
    let (dir, mut store) = store();
    store
        .apply_source_batch(&doc_body("snap.md", "searchable snapshot body"))
        .unwrap();
    // The ingest flow writes manifest rows after applying a batch; the
    // snapshot iterates them, so the test must mirror that.
    store
        .connection()
        .execute(
            "INSERT OR REPLACE INTO manifest \
             (source_id, relative_path, content_hash, extractor_fingerprint, generation, size, mtime_ns, scanned_at_ns) \
             VALUES (?1, 'snap.md', ?2, 'test-fp', 1, 1, 1, 1)",
            rusqlite::params![SRC, "a".repeat(64)],
        )
        .unwrap();
    let info = store.snapshot_create(SRC, "snap", None).unwrap();

    let mut dest = Store::open(dir.path().join("dest.sqlite")).unwrap();
    dest.migrate().unwrap();
    store.snapshot_materialize(&info.id, &mut dest).unwrap();
    let hits = dest.fulltext_match("searchable", 10).unwrap();
    assert_eq!(hits.len(), 1, "restored FTS must stay searchable");
    let (fts_rows, mapped): (i64, i64) = dest
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM node_fts), (SELECT COUNT(*) FROM fts_document)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(fts_rows, 1);
    assert_eq!(mapped, 1, "materialization must rebuild the mapping");
}
