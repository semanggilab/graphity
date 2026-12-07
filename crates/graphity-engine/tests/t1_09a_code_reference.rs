//! Regression for V09: a document reference must resolve to an indexed code symbol.
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::resolver::{resolve_workspace, ResolveOptions};
use groundgraph_store::Store;

#[test]
fn document_symbol_resolves_across_sources_to_rust_code() {
    let db = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    let code = tempfile::tempdir().unwrap();
    std::fs::write(
        docs.path().join("guide.md"),
        "# Guide\n\nSee `Billing::charge`.\n",
    )
    .unwrap();
    std::fs::write(
        code.path().join("billing.rs"),
        "pub struct Billing;\nimpl Billing { pub fn charge(&self) {} }\n",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    for (id, root) in [
        ("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", docs.path()),
        ("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", code.path()),
    ] {
        ingest_structural(&mut store, id, root, &IngestOptions::default()).unwrap();
    }
    let report = resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    assert_eq!(
        report.resolved, 1,
        "code symbol reference should resolve: {report:?}"
    );
    let certainty: String = store
        .connection()
        .query_row(
            "SELECT certainty FROM edge_assertions WHERE indexer='resolver'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        certainty, "candidate",
        "a matching symbol name is not proof of identity"
    );
    std::fs::remove_file(code.path().join("billing.rs")).unwrap();
    ingest_structural(
        &mut store,
        "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        code.path(),
        &IngestOptions::default(),
    )
    .unwrap();
    let report = resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    assert_eq!(report.unresolved, 1, "deleted symbols must not resolve");
}

#[test]
fn duplicate_code_symbols_remain_ambiguous_and_source_scoped() {
    use std::collections::BTreeSet;
    let db = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    std::fs::write(
        docs.path().join("guide.md"),
        "# Guide\n\nSee `Billing::charge`.\n",
    )
    .unwrap();
    for root in [first.path(), second.path()] {
        std::fs::write(
            root.join("billing.rs"),
            "pub struct Billing; impl Billing { pub fn charge(&self) {} }",
        )
        .unwrap();
    }
    let a = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let b = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let c = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    for (id, root) in [(a, docs.path()), (b, first.path()), (c, second.path())] {
        ingest_structural(&mut store, id, root, &IngestOptions::default()).unwrap();
    }
    let all = resolve_workspace(&mut store, &ResolveOptions::default(), None).unwrap();
    assert_eq!((all.resolved, all.ambiguous), (0, 1));
    let scoped = ResolveOptions {
        allowed_sources: Some(BTreeSet::from([a.into(), b.into()])),
        ..Default::default()
    };
    let filtered = resolve_workspace(&mut store, &scoped, None).unwrap();
    assert_eq!((filtered.resolved, filtered.ambiguous), (1, 0));
}

#[test]
fn python_symbols_are_indexed_and_invalid_utf8_is_not_published() {
    let db = tempfile::tempdir().unwrap();
    let code = tempfile::tempdir().unwrap();
    std::fs::write(
        code.path().join("billing.py"),
        "class Billing:\n    def charge(self):\n        pass\n",
    )
    .unwrap();
    std::fs::write(code.path().join("invalid.py"), [0xff, 0xfe]).unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    let report = ingest_structural(
        &mut store,
        "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        code.path(),
        &IngestOptions::default(),
    )
    .unwrap();
    assert!(report.index.extracted.contains(&"billing.py".to_owned()));
    assert!(!report.index.extracted.contains(&"invalid.py".to_owned()));
    let count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM nodes WHERE path='billing.py' AND name='Billing.charge'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    let invalid: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM nodes WHERE path='invalid.py'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(invalid, 0);
}

#[test]
fn removing_an_overload_does_not_reassign_its_identity_to_another() {
    let db = tempfile::tempdir().unwrap();
    let code = tempfile::tempdir().unwrap();
    let path = code.path().join("billing.cpp");
    std::fs::write(
        &path,
        "int charge(int n) { return n; }\nfloat charge(float n) { return n; }\n",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    let source = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    ingest_structural(&mut store, source, code.path(), &IngestOptions::default()).unwrap();
    let ids = |s: &Store| {
        let mut st = s.connection().prepare("SELECT id FROM nodes WHERE path='billing.cpp' AND name='charge' ORDER BY start_line").unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let before = ids(&store);
    assert_eq!(before.len(), 2);
    std::fs::write(&path, "float charge(float n) { return n; }\n").unwrap();
    ingest_structural(&mut store, source, code.path(), &IngestOptions::default()).unwrap();
    assert_eq!(
        ids(&store),
        vec![before[1].clone()],
        "surviving overload must retain its own identity"
    );
    std::fs::write(&path, "float charge(float n) { return n + 1; }\n").unwrap();
    ingest_structural(&mut store, source, code.path(), &IngestOptions::default()).unwrap();
    assert_eq!(
        ids(&store),
        vec![before[1].clone()],
        "body edits must not change declaration identity"
    );
}

#[test]
fn indistinguishable_duplicate_declarations_fail_closed() {
    let db = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("duplicate.cpp"),
        "int charge(int n) { return n; }\nint charge(int n) { return n + 1; }\n",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    let report = ingest_structural(
        &mut store,
        "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        root.path(),
        &IngestOptions::default(),
    )
    .unwrap();
    assert!(
        !report.index.failed.is_empty(),
        "indistinguishable declarations must not receive reassigned identities"
    );
}

#[test]
fn generated_build_and_dependency_code_is_not_indexed_by_default() {
    let db = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    for dir in ["src", "target", "vendor", "build", "dist"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
        std::fs::write(
            root.path().join(dir).join("item.rs"),
            "pub fn marker() {}\n",
        )
        .unwrap();
    }
    std::fs::write(
        root.path().join("secrets.json"),
        "{\"token\":\"synthetic\"}",
    )
    .unwrap();
    std::fs::write(
        root.path().join("credentials.json"),
        "{\"token\":\"synthetic\"}",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    let report = ingest_structural(
        &mut store,
        "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        root.path(),
        &IngestOptions::default(),
    )
    .unwrap();
    assert_eq!(report.index.extracted, ["src/item.rs"]);
}

#[test]
fn code_symbol_limit_reports_failed_file_instead_of_publishing_partial_index() {
    let db = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("code.rs"),
        "fn first() {}\nfn second() {}\n",
    )
    .unwrap();
    let mut store = Store::open(db.path().join("graph.sqlite")).unwrap();
    store.migrate().unwrap();
    let opts = IngestOptions {
        limits: groundgraph_engine::structured_extract::Limits {
            max_nodes: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let report = ingest_structural(
        &mut store,
        "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        root.path(),
        &opts,
    )
    .unwrap();
    assert!(
        !report.index.failed.is_empty(),
        "truncation must be reported as partial"
    );
    let count: i64 = store
        .connection()
        .query_row("SELECT count(*) FROM nodes WHERE path='code.rs'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 0, "partial graph must not be published");
}
