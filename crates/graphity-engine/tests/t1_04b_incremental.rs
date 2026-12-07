//! T1.04.B / V04 — black-box verification of file-level incremental indexing.
//!
//! Acceptance (R04): "Add modify delete rename and no-op fixtures equal clean
//! rebuild". Fixtures are the synthetic files in `fixtures/graphity_t1/good`.
//! Every step compares the incremental graph with a graph rebuilt from scratch
//! on the same directory (nodes, edges, evidence and FTS rows; generation and
//! timestamps are excluded as nondeterministic metadata).

use std::fs;
use std::path::{Path, PathBuf};

use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_store::{ScannedFile, Store, StoreError, WriterLock};

const S: &str = "11111111-1111-4111-8111-111111111111";
const S2: &str = "22222222-2222-4222-8222-222222222222";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/graphity_t1/good")
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            fs::copy(e.path(), dest).unwrap();
        }
    }
}

fn open(dir: &Path) -> Store {
    let mut s = Store::open(dir.join("g.sqlite")).unwrap();
    s.migrate().unwrap();
    s
}

fn rows(s: &Store, sql: &str) -> Vec<String> {
    let mut st = s.connection().prepare(sql).unwrap();
    let n = st.column_count();
    let it = st
        .query_map([], |r| {
            Ok((0..n)
                .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|"))
        })
        .unwrap();
    let mut v: Vec<String> = it.map(Result::unwrap).collect();
    v.sort();
    v
}

/// Normalised, order-independent content of the graph.
fn dump(s: &Store) -> Vec<String> {
    let mut all = Vec::new();
    for sql in [
        "SELECT id, kind, path, name, start_line, end_line, content_hash, source_id, metadata_json FROM nodes",
        "SELECT id, from_id, to_id, kind, source, certainty, status, source_id FROM edge_assertions",
        "SELECT id, artifact_id, kind, path, snippet, hash FROM evidence",
        "SELECT node_id, body FROM node_fts",
    ] {
        all.extend(rows(s, sql));
    }
    all
}

fn clean_rebuild(root: &Path) -> Vec<String> {
    let d = tempfile::tempdir().unwrap();
    let mut s = open(d.path());
    ingest_structural(&mut s, S, root, &IngestOptions::default()).unwrap();
    dump(&s)
}

fn ingest(s: &mut Store, root: &Path) -> groundgraph_engine::ingest::IngestReport {
    ingest_structural(s, S, root, &IngestOptions::default()).unwrap()
}

#[test]
fn add_modify_delete_rename_noop_equal_clean_rebuild() {
    let (db, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    copy_dir(&fixture(), work.path());
    let mut s = open(db.path());
    let base = ingest(&mut s, work.path());
    assert_eq!(base.index.extracted.len(), 9, "{:?}", base.index.extracted);
    assert_eq!(dump(&s), clean_rebuild(work.path()), "baseline");

    // no-op
    let gen0 = s.current_generation().unwrap();
    let noop = ingest(&mut s, work.path());
    assert!(noop.index.extracted.is_empty() && noop.index.removed.is_empty());
    assert_eq!(s.current_generation().unwrap(), gen0);
    assert_eq!(dump(&s), clean_rebuild(work.path()), "no-op");

    // add
    fs::write(
        work.path().join("extra.md"),
        "# Extra\nA new section.\n## Child\nChild text.\n",
    )
    .unwrap();
    let r = ingest(&mut s, work.path());
    assert_eq!(r.index.extracted, ["extra.md"]);
    assert_eq!(dump(&s), clean_rebuild(work.path()), "add");

    // modify
    let readme = fs::read_to_string(work.path().join("README.md")).unwrap();
    fs::write(
        work.path().join("README.md"),
        format!("{readme}\n## Appendix\nNew appendix.\n"),
    )
    .unwrap();
    let r = ingest(&mut s, work.path());
    assert_eq!(r.index.extracted, ["README.md"]);
    assert_eq!(dump(&s), clean_rebuild(work.path()), "modify");

    // delete
    fs::remove_file(work.path().join("notes.txt")).unwrap();
    let r = ingest(&mut s, work.path());
    assert_eq!(r.index.removed, ["notes.txt"]);
    assert_eq!(dump(&s), clean_rebuild(work.path()), "delete");

    // rename (identical content, new path)
    fs::rename(
        work.path().join("config.yaml"),
        work.path().join("settings.yaml"),
    )
    .unwrap();
    let r = ingest(&mut s, work.path());
    assert_eq!(
        r.index.renamed,
        [("config.yaml".to_string(), "settings.yaml".to_string())]
    );
    assert_eq!(dump(&s), clean_rebuild(work.path()), "rename");

    // mixed change set in one run
    fs::write(
        work.path().join("data.xml"),
        "<root><item id=\"1\">changed</item></root>",
    )
    .unwrap();
    fs::remove_file(work.path().join("extra.md")).unwrap();
    fs::write(work.path().join("new.json"), "{\"z\":[1,2]}").unwrap();
    ingest(&mut s, work.path());
    assert_eq!(dump(&s), clean_rebuild(work.path()), "mixed");

    // repeat: still a no-op
    assert!(ingest(&mut s, work.path()).index.extracted.is_empty());
}

#[test]
fn dependency_change_reextracts_unchanged_dependents_only() {
    let (db, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    copy_dir(&fixture(), work.path());
    let mut s = open(db.path());
    ingest(&mut s, work.path());
    s.set_dependencies(
        S,
        "openapi.yaml",
        &[("schema.sql".into(), "uses tables".into())],
    )
    .unwrap();
    assert!(ingest(&mut s, work.path()).index.extracted.is_empty());
    fs::write(
        work.path().join("schema.sql"),
        "CREATE TABLE invoices (id INTEGER);",
    )
    .unwrap();
    let r = ingest(&mut s, work.path());
    assert_eq!(r.index.extracted, ["openapi.yaml", "schema.sql"]);
}

#[test]
fn failed_extraction_is_visibly_stale_keeps_old_data_and_recovers() {
    let (db, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    copy_dir(&fixture(), work.path());
    let mut s = open(db.path());
    ingest(&mut s, work.path());
    let before = rows(&s, "SELECT id FROM nodes WHERE id LIKE '%config.json%'");
    assert!(!before.is_empty());
    fs::write(work.path().join("config.json"), "{\"broken\": ").unwrap();
    let r = ingest(&mut s, work.path());
    assert_eq!(r.index.failed.len(), 1);
    assert_eq!(r.index.failed[0].0, "config.json");
    assert_eq!(
        rows(&s, "SELECT relative_path FROM dirty_journal").len(),
        1,
        "visible as stale"
    );
    assert_eq!(
        rows(&s, "SELECT id FROM nodes WHERE id LIKE '%config.json%'"),
        before,
        "old data kept"
    );
    // still failing next run: retried, still reported (no silent success)
    assert_eq!(ingest(&mut s, work.path()).index.failed.len(), 1);
    // fix: recovers and equals a clean rebuild
    fs::write(work.path().join("config.json"), "{\"fixed\": true}").unwrap();
    let r = ingest(&mut s, work.path());
    assert!(r.index.failed.is_empty());
    assert!(rows(&s, "SELECT * FROM dirty_journal").is_empty());
    assert_eq!(dump(&s), clean_rebuild(work.path()));
}

#[test]
fn sources_are_isolated_even_with_identical_relative_paths() {
    let (db, a, b) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    copy_dir(&fixture(), a.path());
    copy_dir(&fixture(), b.path());
    let mut s = open(db.path());
    ingest_structural(&mut s, S, a.path(), &IngestOptions::default()).unwrap();
    ingest_structural(&mut s, S2, b.path(), &IngestOptions::default()).unwrap();
    fn count(s: &Store, sid: &str) -> usize {
        rows(s, &format!("SELECT id FROM nodes WHERE source_id='{sid}'")).len()
    }
    let (na, nb) = (count(&s, S), count(&s, S2));
    assert_eq!(na, nb);
    assert!(
        rows(
            &s,
            &format!("SELECT id FROM nodes WHERE id NOT LIKE '{S}::%' AND id NOT LIKE '{S2}::%'")
        )
        .is_empty(),
        "every id is source-namespaced"
    );
    fs::remove_file(a.path().join("README.md")).unwrap();
    ingest_structural(&mut s, S, a.path(), &IngestOptions::default()).unwrap();
    assert!(count(&s, S) < na);
    assert_eq!(count(&s, S2), nb, "the other source is untouched");
}

#[test]
fn concurrent_writer_and_unsafe_paths_fail_closed_without_changing_the_graph() {
    let (db, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    copy_dir(&fixture(), work.path());
    let mut s = open(db.path());
    ingest(&mut s, work.path());
    let before = dump(&s);
    fs::write(work.path().join("extra.md"), "# E\nx\n").unwrap();
    {
        let _held = WriterLock::try_acquire(&db.path().join("g.sqlite")).unwrap();
        let err = ingest_structural(&mut s, S, work.path(), &IngestOptions::default()).unwrap_err();
        assert!(
            matches!(
                err.downcast_ref::<StoreError>(),
                Some(StoreError::WriterBusy(_))
            ),
            "{err:#}"
        );
        assert_eq!(dump(&s), before);
    }
    for bad in ["../evil.md", "/abs.md", "a/../../b.md", ""] {
        assert!(
            s.plan_delta(S, &[ScannedFile::new(bad, "h")], "fp")
                .is_err(),
            "{bad:?}"
        );
    }
    for bad_id in ["", "a::b", "has space"] {
        assert!(s.plan_delta(bad_id, &[], "fp").is_err(), "{bad_id:?}");
    }
    assert_eq!(dump(&s), before);
}
