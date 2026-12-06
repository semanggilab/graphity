//! T2.04.B independent adversarial checks for snapshots/history. Synthetic data.
use std::collections::BTreeSet;

use groundgraph_engine::history::query_snapshot;
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::resolver::{resolve_workspace, ResolveOptions};
use groundgraph_store::Store;

const S: &str = "11111111-1111-4111-8111-111111111111";
const T: &str = "22222222-2222-4222-8222-222222222222";

struct Fx {
    _d: tempfile::TempDir,
    root: tempfile::TempDir,
    store: Store,
}

fn fx() -> Fx {
    let d = tempfile::tempdir().unwrap();
    let mut store = Store::open(d.path().join("g.sqlite")).unwrap();
    store.migrate().unwrap();
    Fx {
        _d: d,
        root: tempfile::tempdir().unwrap(),
        store,
    }
}

fn w(fx: &Fx, p: &str, t: &str) {
    std::fs::write(fx.root.path().join(p), t).unwrap();
}

fn ingest(fx: &mut Fx, sid: &str) {
    ingest_structural(
        &mut fx.store,
        sid,
        fx.root.path(),
        &IngestOptions::default(),
    )
    .unwrap();
}

fn resolve(fx: &mut Fx) {
    resolve_workspace(
        &mut fx.store,
        &ResolveOptions {
            allowed_sources: Some(BTreeSet::from([S.to_string()])),
            force: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
}

#[test]
fn diff_reports_removed_resolver_link() {
    let mut f = fx();
    w(&f, "guide.md", "# Guide\n\nSee R09.\n");
    w(&f, "req.md", "# R09 Relationship\n\nDefinition.\n");
    ingest(&mut f, S);
    resolve(&mut f);
    let edges: i64 = f
        .store
        .connection()
        .query_row(
            "SELECT count(*) FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edges, 1, "fixture must contain one resolved link");
    f.store.snapshot_create(S, "v1", None).unwrap();
    // only req.md changes; guide.md bytes are identical, but its link is now gone
    w(&f, "req.md", "# R10 Other\n\nNothing about the old id.\n");
    ingest(&mut f, S);
    resolve(&mut f);
    let edges: i64 = f
        .store
        .connection()
        .query_row(
            "SELECT count(*) FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edges, 0, "live graph lost the link");
    f.store.snapshot_create(S, "v2", None).unwrap();
    let d = f.store.snapshot_diff("v1", "v2").unwrap();
    assert!(
        d.edges_removed
            .iter()
            .any(|e| e.contains("references") || e.contains("resolver")),
        "diff must report the removed resolver link; files_changed={:?} edges_removed={:?}",
        d.files_changed,
        d.edges_removed
    );
}

#[test]
fn tampered_blob_with_recomputed_hash_and_hostile_columns_fails_closed() {
    let mut f = fx();
    w(&f, "a.md", "# Alpha\n\nquasar text\n");
    ingest(&mut f, S);
    f.store.snapshot_create(S, "v1", None).unwrap();
    let (bh, payload): (String, String) = f
        .store
        .connection()
        .query_row(
            "SELECT blob_hash,payload FROM snapshot_blob LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&payload).unwrap();
    v["tables"]["nodes"]["cols"][0] =
        serde_json::json!("id) VALUES ('x'); DROP TABLE manifest; --");
    let evil = serde_json::to_string(&v).unwrap();
    // attacker also fixes the content address + entry pointer
    use sha2::{Digest, Sha256};
    let nh: String = Sha256::digest(evil.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let c = f.store.connection();
    c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    c.execute(
        "UPDATE snapshot_entry SET blob_hash=?1 WHERE blob_hash=?2",
        [&nh, &bh],
    )
    .unwrap();
    c.execute(
        "INSERT INTO snapshot_blob (blob_hash,size,payload) VALUES (?1,?2,?3)",
        rusqlite::params![nh, evil.len() as i64, evil],
    )
    .unwrap();
    let res = query_snapshot(&f.store, "v1", "quasar", 10);
    assert!(res.is_err(), "hostile column names must be rejected");
    let m: i64 = f
        .store
        .connection()
        .query_row("SELECT count(*) FROM manifest", [], |r| r.get(0))
        .unwrap();
    assert!(m > 0, "live manifest must be untouched");
    // plain payload edit without rehash must also fail
    let c = f.store.connection();
    c.execute(
        "UPDATE snapshot_blob SET payload=?1 WHERE blob_hash=?2",
        rusqlite::params![payload.replace("quasar", "zzzzzz"), nh],
    )
    .unwrap();
    assert!(query_snapshot(&f.store, "v1", "quasar", 10).is_err());
}

#[test]
fn gc_keeps_blobs_shared_with_surviving_snapshots_and_pinned_ones() {
    let mut f = fx();
    w(&f, "a.md", "# Alpha\n\nquasar text\n");
    w(&f, "b.md", "# Beta\n\nstable beta\n");
    ingest(&mut f, S);
    f.store.snapshot_create(S, "v1", None).unwrap();
    w(&f, "a.md", "# Alpha\n\nnebula text\n");
    ingest(&mut f, S);
    f.store.snapshot_create(S, "v2", None).unwrap();
    w(&f, "a.md", "# Alpha\n\npulsar text\n");
    ingest(&mut f, S);
    f.store.snapshot_create(S, "v3", None).unwrap();
    f.store.snapshot_pin("v1", true).unwrap();
    let r = f.store.snapshot_gc(1).unwrap();
    assert_eq!(r.snapshots_deleted, 1, "v2 only");
    for (label, term) in [("v1", "quasar"), ("v3", "pulsar")] {
        let q = query_snapshot(&f.store, label, term, 10).unwrap();
        assert!(!q.results.is_empty(), "{label} lost data after GC");
    }
    let q = query_snapshot(&f.store, "v3", "stable", 10).unwrap();
    assert!(!q.results.is_empty(), "shared blob (b.md) lost after GC");
    assert!(f.store.snapshot_get("v2").is_err());
    // keep_last 0 never removes pinned
    f.store.snapshot_gc(0).unwrap();
    assert!(f.store.snapshot_get("v1").is_ok());
}

#[test]
fn removing_a_source_also_purges_its_historical_snapshots() {
    let mut f = fx();
    w(&f, "secret.md", "# Secret\n\nquasarsecret token\n");
    ingest(&mut f, S);
    f.store.snapshot_create(S, "v1", None).unwrap();
    f.store.remove_source(S).unwrap();
    let still = query_snapshot(&f.store, "v1", "quasarsecret", 10);
    assert!(
        still.is_err() || still.unwrap().results.is_empty(),
        "content of an unregistered/removed source is still readable through history"
    );
}

#[test]
fn stale_files_make_the_snapshot_partial_and_hostile_queries_do_not_panic() {
    let mut f = fx();
    w(&f, "a.md", "# Alpha\n\nquasar text\n");
    ingest(&mut f, S);
    f.store
        .connection()
        .execute(
            "INSERT INTO dirty_journal (source_id,relative_path,reason) VALUES (?1,'a.md','x')",
            [S],
        )
        .unwrap();
    let info = f.store.snapshot_create(S, "v1", None).unwrap();
    assert!(info.partial());
    let q = query_snapshot(&f.store, "v1", "quasar", 10).unwrap();
    assert!(q.partial && q.warnings.len() >= 2);
    for hostile in [
        "\") OR 1=1 --",
        "NEAR(",
        "a AND",
        "*",
        "\"",
        "' ; DROP TABLE nodes; --",
        "\u{0}",
        &"é".repeat(2000),
        "col:val",
        "-x",
        "(((",
    ] {
        let _ = query_snapshot(&f.store, "v1", hostile, 5);
    }
    assert!(query_snapshot(&f.store, "v1", "x", 0).is_err());
    assert!(query_snapshot(&f.store, "v1", "x", 101).is_err());
    assert!(query_snapshot(&f.store, "v1", &"x".repeat(5000), 5).is_err());
    assert!(query_snapshot(&f.store, "nope", "x", 5).is_err());
}

#[test]
fn snapshots_of_two_sources_do_not_cross_diff_or_resolve_by_ambiguous_label() {
    let mut f = fx();
    w(&f, "a.md", "# Alpha\n\nquasar text\n");
    ingest(&mut f, S);
    ingest(&mut f, T);
    f.store.snapshot_create(S, "rel", None).unwrap();
    f.store.snapshot_create(T, "rel", None).unwrap();
    assert!(
        f.store.snapshot_get("rel").is_err(),
        "ambiguous label must not resolve"
    );
    let ids: Vec<_> = f
        .store
        .snapshot_list(None)
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert!(f.store.snapshot_diff(&ids[0], &ids[1]).is_err());
    // queries by id are confined to that snapshot's source
    let q = query_snapshot(&f.store, &ids[0], "quasar", 10).unwrap();
    assert!(q.results.iter().all(|h| h.node_id.starts_with(S)));
}
