//! T2.04.A (R16/V16): content-addressed snapshots, historical materialization,
//! diff, retention/GC, tamper detection and backup/restore. Synthetic data.
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_store::backup::{backup_workspace, restore_workspace_backup};
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::{Store, StoreError, WriterLock};

const S: &str = "11111111-1111-4111-8111-111111111111";

struct Fx {
    _d: tempfile::TempDir,
    root: tempfile::TempDir,
    db: std::path::PathBuf,
    store: Store,
}

fn fx() -> Fx {
    let d = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let db = d.path().join("g.sqlite");
    let mut store = Store::open(&db).unwrap();
    store.migrate().unwrap();
    Fx {
        _d: d,
        root,
        db,
        store,
    }
}

fn w(fx: &Fx, p: &str, t: &str) {
    std::fs::write(fx.root.path().join(p), t).unwrap();
}

fn ingest(fx: &mut Fx) {
    ingest_structural(&mut fx.store, S, fx.root.path(), &IngestOptions::default()).unwrap();
}

/// Normalized dump of one source's graph (rows only, no volatile columns).
fn dump(s: &Store) -> Vec<String> {
    let c = s.connection();
    let mut out = Vec::new();
    for (sql, n) in [
        ("SELECT id,kind,path,name,start_line,end_line,content_hash,stable_key,source_file,indexer,metadata_json,source_id FROM nodes WHERE source_id=?1 ORDER BY id", 12),
        ("SELECT id,from_id,to_id,kind,source,certainty,status,confidence,evidence_json,source_file,indexer,metadata_json,source_id FROM edge_assertions WHERE source_id=?1 ORDER BY id", 13),
        ("SELECT node_id,body FROM node_fts WHERE node_id IN (SELECT id FROM nodes WHERE source_id=?1) ORDER BY node_id", 2),
        ("SELECT relative_path,target_kind,target_id FROM contribution WHERE source_id=?1 ORDER BY 1,2,3", 3),
        ("SELECT relative_path,content_hash,extractor_fingerprint FROM manifest WHERE source_id=?1 ORDER BY 1", 3),
    ] {
        let mut st = c.prepare(sql).unwrap();
        let rows = st
            .query_map([S], |r| {
                Ok((0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|"))
            })
            .unwrap();
        out.extend(rows.map(Result::unwrap));
    }
    out
}

fn fts(s: &Store, term: &str) -> i64 {
    s.connection()
        .query_row(
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH ?1",
            [term],
            |r| r.get(0),
        )
        .unwrap()
}

fn fresh() -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let mut s = Store::open(d.path().join("h.sqlite")).unwrap();
    s.migrate().unwrap();
    (d, s)
}

fn two_versions(fx: &mut Fx) -> (Vec<String>, Vec<String>) {
    w(fx, "a.md", "# Alpha\n\nquasar original text\n");
    w(fx, "b.md", "# Beta\n\nbeta stays\n");
    w(fx, "keep.md", "# Keep\n\nunchanged forever\n");
    ingest(fx);
    let d1 = dump(&fx.store);
    fx.store.snapshot_create(S, "v1", Some("rev-1")).unwrap();
    w(fx, "a.md", "# Alpha\n\nnebula rewritten text\n");
    std::fs::remove_file(fx.root.path().join("b.md")).unwrap();
    w(fx, "c.md", "# Gamma\n\nfresh file\n");
    ingest(fx);
    let d2 = dump(&fx.store);
    fx.store.snapshot_create(S, "v2", Some("rev-2")).unwrap();
    (d1, d2)
}

#[test]
fn materialized_snapshot_equals_the_graph_at_capture_time() {
    let mut f = fx();
    let (d1, d2) = two_versions(&mut f);
    assert_ne!(d1, d2);
    for (label, expect) in [("v1", &d1), ("v2", &d2)] {
        let (_t, mut dest) = fresh();
        let info = f.store.snapshot_materialize(label, &mut dest).unwrap();
        assert_eq!(
            &dump(&dest),
            expect,
            "snapshot {label} must equal the captured graph"
        );
        assert!(!info.partial());
    }
    // historical query: old text only in v1, new text only in v2 and live
    let (_t1, mut h1) = fresh();
    f.store.snapshot_materialize("v1", &mut h1).unwrap();
    assert!(fts(&h1, "quasar") > 0 && fts(&h1, "nebula") == 0);
    assert!(fts(&f.store, "nebula") > 0 && fts(&f.store, "quasar") == 0);
    // the live graph was never touched by snapshotting/materializing
    assert_eq!(dump(&f.store), d2);
}

#[test]
fn diff_reports_file_and_graph_changes_exactly() {
    let mut f = fx();
    two_versions(&mut f);
    let d = f.store.snapshot_diff("v1", "v2").unwrap();
    assert_eq!(d.files_added, vec!["c.md"]);
    assert_eq!(d.files_removed, vec!["b.md"]);
    assert_eq!(d.files_changed, vec!["a.md"]);
    assert!(d.counts["nodes_added"] > 0 && d.counts["nodes_removed"] > 0);
    let same = f.store.snapshot_diff("v2", "v2").unwrap();
    assert!(same.files_added.is_empty() && same.files_changed.is_empty());
    assert_eq!(same.counts["nodes_added"] + same.counts["nodes_removed"], 0);
    let back = f.store.snapshot_diff("v2", "v1").unwrap();
    assert_eq!(back.files_added, vec!["b.md"]);
    assert_eq!(back.files_removed, vec!["c.md"]);
}

#[test]
fn blobs_are_content_addressed_and_gc_keeps_referenced_data() {
    let mut f = fx();
    two_versions(&mut f);
    let blobs = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT COUNT(*) FROM snapshot_blob", [], |r| r.get(0))
            .unwrap()
    };
    let entries: i64 = f
        .store
        .connection()
        .query_row("SELECT COUNT(*) FROM snapshot_entry", [], |r| r.get(0))
        .unwrap();
    assert!(
        blobs(&f.store) < entries,
        "unchanged files must share a blob"
    );
    // pinned v1 survives GC even with keep_last = 1
    f.store.snapshot_pin("v1", true).unwrap();
    let r = f.store.snapshot_gc(1).unwrap();
    assert_eq!(r.snapshots_deleted, 0);
    assert!(
        f.store.snapshot_delete("v1").is_err(),
        "pinned snapshot cannot be deleted"
    );
    f.store.snapshot_pin("v1", false).unwrap();
    let before = blobs(&f.store);
    let r = f.store.snapshot_gc(1).unwrap();
    assert_eq!(r.snapshots_deleted, 1);
    assert!(
        r.blobs_deleted > 0 && blobs(&f.store) == before - i64::try_from(r.blobs_deleted).unwrap()
    );
    assert!(f.store.snapshot_get("v1").is_err());
    // the surviving snapshot is still fully restorable (shared blobs retained)
    let (_t, mut dest) = fresh();
    f.store.snapshot_materialize("v2", &mut dest).unwrap();
    assert_eq!(dump(&dest), dump(&f.store));
    // no orphan blobs remain
    let orphans: i64 = f
        .store
        .connection()
        .query_row("SELECT COUNT(*) FROM snapshot_blob WHERE blob_hash NOT IN (SELECT blob_hash FROM snapshot_entry)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(orphans, 0);
}

#[test]
fn tampered_blobs_labels_and_targets_fail_closed() {
    let mut f = fx();
    two_versions(&mut f);
    assert!(
        f.store.snapshot_create(S, "v1", None).is_err(),
        "labels are immutable"
    );
    assert!(f.store.snapshot_create(S, "bad\nlabel", None).is_err());
    assert!(f.store.snapshot_create(S, "", None).is_err());
    assert!(f.store.snapshot_get("missing").is_err());
    // materialization target must be empty
    assert!(f
        .store
        .snapshot_materialize("v1", &mut Store::open(&f.db).unwrap())
        .is_err());
    // tamper with a blob: content hash check must reject it
    f.store
        .connection()
        .execute("UPDATE snapshot_blob SET payload=replace(payload,'quasar','QUASAR') WHERE payload LIKE '%quasar%'", [])
        .unwrap();
    let (_t, mut dest) = fresh();
    assert!(f.store.snapshot_materialize("v1", &mut dest).is_err());
    assert!(f.store.snapshot_diff("v1", "v2").is_err());
}

#[test]
fn snapshots_respect_the_writer_lock_and_flag_stale_files() {
    let mut f = fx();
    w(&f, "a.md", "# A\n\ntext\n");
    ingest(&mut f);
    {
        let _held = WriterLock::try_acquire(&f.db).unwrap();
        assert!(matches!(
            f.store.snapshot_create(S, "x", None),
            Err(StoreError::WriterBusy(_))
        ));
    }
    f.store
        .connection()
        .execute("INSERT INTO dirty_journal (source_id,relative_path,reason) VALUES (?1,'a.md','extract failed')", [S])
        .unwrap();
    let info = f.store.snapshot_create(S, "stale", None).unwrap();
    assert!(
        info.partial() && info.stale_files == 1,
        "stale capture must be flagged partial"
    );
}

#[test]
fn snapshots_survive_backup_and_restore() {
    let home = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = reg.create_workspace("one", "One").unwrap();
    let source = reg
        .add_source(&ws.id, None, "docs", src.path(), SourceKind::Documentation)
        .unwrap();
    std::fs::write(src.path().join("a.md"), "# A\n\nzenith text\n").unwrap();
    let mut s = Store::open(reg.workspace_db_path(&ws)).unwrap();
    s.migrate().unwrap();
    ingest_structural(&mut s, &source.id, src.path(), &IngestOptions::default()).unwrap();
    s.snapshot_create(&source.id, "base", None).unwrap();
    drop(s);
    let bundle = out.path().join("b");
    backup_workspace(&reg, "one", &bundle).unwrap();
    let restored = out.path().join("r");
    restore_workspace_backup(&bundle, &restored).unwrap();
    let rr = Registry::open_read_only(restored.join("registry.sqlite")).unwrap();
    let rs = Store::open(rr.workspace_db_path_checked(&ws).unwrap()).unwrap();
    assert_eq!(rs.snapshot_list(None).unwrap().len(), 1);
    let (_t, mut dest) = fresh();
    rs.snapshot_materialize("base", &mut dest).unwrap();
    assert!(fts(&dest, "zenith") > 0);
}
