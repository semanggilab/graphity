//! Integration tests for the store repository APIs.

use graphity_core::{
    ArtifactId, EdgeAssertion, EdgeKind, EdgeSource, Evidence, EvidenceKind, Node, NodeKind,
    SymbolRange,
};
use graphity_store::{FileIndexEntry, FulltextRow, Store};
use tempfile::TempDir;

fn fresh_store() -> (TempDir, Store) {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("graph.db");
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    (tmp, store)
}

/// Count the orphan-marker rows across the three tables `sweep_orphans`
/// reclaims (`evidence` / `symbol_ranges` / `node_fts`) whose referenced id is
/// the synthetic `"ghost"` that no `nodes` row ever carries. Used by the #137
/// tests to prove a pass touched — or did not touch — the orphan set.
fn ghost_orphan_count(store: &Store) -> i64 {
    let conn = store.connection();
    let ev: i64 = conn
        .query_row(
            "SELECT count(*) FROM evidence WHERE artifact_id = 'ghost'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let sr: i64 = conn
        .query_row(
            "SELECT count(*) FROM symbol_ranges WHERE symbol_id = 'ghost'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let ft: i64 = conn
        .query_row(
            "SELECT count(*) FROM node_fts WHERE node_id = 'ghost'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    ev + sr + ft
}

/// Seed the three orphan-marker rows (`evidence` / `symbol_ranges` /
/// `node_fts`) all referencing the synthetic `"ghost"` node id that no `nodes`
/// row carries, plus the FTS mapping entry the sweep walks. `ghost_orphan_count`
/// stays 3; the sweep reclaims those 3 rows plus the mapping entry.
fn seed_ghost_orphans(store: &Store) {
    let conn = store.connection();
    conn.execute(
        "INSERT INTO evidence (id, artifact_id, kind) VALUES ('ev-ghost', 'ghost', 'import')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO symbol_ranges (file_path, symbol_id, start_line, end_line, symbol_kind, \
         qualified_name) VALUES ('g.dart', 'ghost', 1, 2, 'dart_class', 'G')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO node_fts (rowid, node_id, body) VALUES (987654, 'ghost', 'ghost body words')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO fts_document (node_id, fts_rowid) VALUES ('ghost', 987654)",
        [],
    )
    .unwrap();
}

/// Multi-row VALUES upserts must behave exactly like row-at-a-time upserts:
/// same rows land, conflicts update in place, and chunking (more rows than
/// one statement carries) is invisible. This is the ingest hot path — 84k
/// symbols on spring-framework went through one VDBE dispatch per row before.
#[test]
fn bulk_upsert_nodes_and_edges_match_row_at_a_time_semantics() {
    let (_tmp, mut store) = fresh_store();

    // 1100 nodes forces at least three 512-row chunks (two full + a tail).
    let mut nodes: Vec<Node> = (0..1100)
        .map(|i| {
            let mut n = Node::new(
                ArtifactId::new(format!("sym::n{i:03}")),
                NodeKind::CFunction,
            );
            n.name = Some(format!("fn_{i}"));
            n.path = Some(format!("src/f{}.rs", i % 7));
            n.start_line = Some(1);
            n.end_line = Some(10);
            n.indexer = Some("bulk_test".into());
            n
        })
        .collect();
    store.upsert_nodes_bulk(&nodes).expect("bulk insert nodes");
    assert_eq!(store.list_all_nodes().expect("list").len(), 1100);

    // Re-upserting with changed names must UPDATE, never duplicate.
    for n in &mut nodes {
        n.name = Some(format!("{}_v2", n.name.take().unwrap()));
    }
    store.upsert_nodes_bulk(&nodes).expect("bulk upsert nodes");
    let all = store.list_all_nodes().expect("list");
    assert_eq!(all.len(), 1100);
    assert!(all
        .iter()
        .all(|n| n.name.as_deref().unwrap_or("").ends_with("_v2")));

    // Edges: same contract, plus mixed insert/update in one call.
    let edges: Vec<EdgeAssertion> = (0..70)
        .map(|i| {
            EdgeAssertion::fact(
                ArtifactId::new(format!("sym::n{:03}", i)),
                ArtifactId::new(format!("sym::n{:03}", (i + 1) % 70)),
                EdgeKind::Calls,
                EdgeSource::LanguageAdapter,
            )
        })
        .collect();
    store.upsert_edges_bulk(&edges).expect("bulk insert edges");
    assert_eq!(
        store.list_edges_by_kind(EdgeKind::Calls).expect("k").len(),
        70
    );
    store.upsert_edges_bulk(&edges).expect("bulk re-upsert");
    assert_eq!(
        store.list_edges_by_kind(EdgeKind::Calls).expect("k").len(),
        70,
        "re-upsert must not duplicate edges"
    );

    // Empty input is a no-op, not an error.
    store.upsert_nodes_bulk(&[]).expect("empty nodes ok");
    store.upsert_edges_bulk(&[]).expect("empty edges ok");
}

#[test]
fn upsert_node_is_idempotent_and_round_trips() {
    let (_tmp, mut store) = fresh_store();
    let mut node = Node::new(
        ArtifactId::new("req::REQ-WATERMARK-001"),
        NodeKind::Requirement,
    );
    node.name = Some("Auto watermark placement".into());
    node.path = Some("docs/watermark.md".into());
    node.start_line = Some(1);
    node.end_line = Some(20);

    store.upsert_node(&node).expect("first upsert");
    store.upsert_node(&node).expect("second upsert idempotent");

    let loaded = store
        .find_node(&node.id)
        .expect("query")
        .expect("node exists");
    assert_eq!(loaded, node);

    let requirements = store
        .list_nodes_by_kind(NodeKind::Requirement)
        .expect("list");
    assert_eq!(requirements.len(), 1);
    assert_eq!(requirements[0].id, node.id);
}

#[test]
fn upsert_edge_is_idempotent_and_indexes_by_kind() {
    let (_tmp, mut store) = fresh_store();
    let edge = EdgeAssertion::declared(
        ArtifactId::new("dart_class::a.dart#Foo"),
        ArtifactId::new("req::REQ-1"),
        EdgeKind::DeclaresImplementation,
        EdgeSource::ExternalManifest,
    );
    store.upsert_edge(&edge).expect("first upsert");
    store.upsert_edge(&edge).expect("second upsert idempotent");

    let listed = store
        .list_edges_by_kind(EdgeKind::DeclaresImplementation)
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0], edge);

    let outgoing = store.list_edges_from(&edge.from_id).unwrap();
    assert_eq!(outgoing.len(), 1);
    let incoming = store.list_edges_to(&edge.to_id).unwrap();
    assert_eq!(incoming.len(), 1);
}

#[test]
fn upsert_evidence_round_trips() {
    let (_tmp, mut store) = fresh_store();
    let ev = Evidence {
        id: ArtifactId::new("ev::1"),
        artifact_id: ArtifactId::new("a"),
        kind: EvidenceKind::DocSection,
        path: Some("docs/a.md".into()),
        start_line: Some(2),
        end_line: Some(5),
        snippet: Some("# H".into()),
        hash: None,
        metadata_json: None,
    };
    store.upsert_evidence(&ev).unwrap();
    store.upsert_evidence(&ev).unwrap();
    let listed = store.list_evidence_for_artifact(&ev.artifact_id).unwrap();
    assert_eq!(listed, vec![ev]);
}

#[test]
fn symbol_ranges_query_by_file_and_line() {
    let (_tmp, mut store) = fresh_store();
    let class_id = ArtifactId::new("dart_class::a.dart#Foo");
    let method_id = ArtifactId::new("dart_method::a.dart#Foo.bar");

    store
        .upsert_symbol_range(&SymbolRange {
            file_path: "a.dart".into(),
            symbol_id: class_id.clone(),
            start_line: 1,
            end_line: 20,
            symbol_kind: NodeKind::DartClass,
            qualified_name: "Foo".into(),
            parent_symbol_id: None,
        })
        .unwrap();
    store
        .upsert_symbol_range(&SymbolRange {
            file_path: "a.dart".into(),
            symbol_id: method_id.clone(),
            start_line: 5,
            end_line: 10,
            symbol_kind: NodeKind::DartMethod,
            qualified_name: "Foo.bar".into(),
            parent_symbol_id: Some(class_id.clone()),
        })
        .unwrap();
    // Idempotent: re-upserting the method must not duplicate.
    store
        .upsert_symbol_range(&SymbolRange {
            file_path: "a.dart".into(),
            symbol_id: method_id.clone(),
            start_line: 5,
            end_line: 10,
            symbol_kind: NodeKind::DartMethod,
            qualified_name: "Foo.bar".into(),
            parent_symbol_id: Some(class_id.clone()),
        })
        .unwrap();

    let all = store.list_symbol_ranges_for_file("a.dart").unwrap();
    assert_eq!(all.len(), 2);

    let hits = store.find_symbols_intersecting("a.dart", 7, 8).unwrap();
    let ids: Vec<_> = hits.iter().map(|r| r.symbol_id.clone()).collect();
    assert!(ids.contains(&class_id));
    assert!(ids.contains(&method_id));
}

/// Pins the *asymmetric* intersection semantics so a future param reshuffle in
/// `find_symbols_intersecting` (the query mixes `start`/`end` across the two
/// columns) cannot silently swap them (#178). One symbol spans `[5, 10]`; every
/// boundary case below distinguishes the correct predicate
/// (`start_line <= end AND end_line >= start`) from a transposed one.
#[test]
fn find_symbols_intersecting_respects_asymmetric_bounds() {
    let (_tmp, mut store) = fresh_store();
    let sym = ArtifactId::new("dart_method::b.dart#Foo.bar");
    store
        .upsert_symbol_range(&SymbolRange {
            file_path: "b.dart".into(),
            symbol_id: sym.clone(),
            start_line: 5,
            end_line: 10,
            symbol_kind: NodeKind::DartMethod,
            qualified_name: "Foo.bar".into(),
            parent_symbol_id: None,
        })
        .unwrap();

    let hit = |start: u32, end: u32| {
        store
            .find_symbols_intersecting("b.dart", start, end)
            .unwrap()
            .iter()
            .any(|r| r.symbol_id == sym)
    };

    // Partial overlaps from each side — a transposed predicate misses these.
    assert!(
        hit(8, 12),
        "query starts inside the symbol, extends past its end"
    );
    assert!(hit(1, 7), "query ends inside the symbol, starts before it");
    // Exact edge touches must count as intersecting.
    assert!(hit(1, 5), "touch at the symbol's first line");
    assert!(hit(10, 15), "touch at the symbol's last line");
    // Fully disjoint on either side must not.
    assert!(!hit(1, 4), "entirely above the symbol");
    assert!(!hit(11, 20), "entirely below the symbol");
    // Wrong file never matches.
    assert!(
        store
            .find_symbols_intersecting("other.dart", 5, 10)
            .unwrap()
            .is_empty(),
        "file_path is scoped"
    );
}

/// #140: every adjacency lookup runs `WHERE <col> = ? ORDER BY id`. The `id`
/// column is TEXT, so a single-column index on `<col>` locates the rows but
/// leaves their TEXT-id order to a `USE TEMP B-TREE FOR ORDER BY` — paid on
/// every call, and search/slice/impact fan out thousands per query. A composite
/// `(<col>, id)` covering index yields the rows already in id order, so the sort
/// disappears. This pins the query plan: each lookup must use its composite
/// index and never sort.
#[test]
fn adjacency_queries_avoid_a_sort_via_composite_indexes() {
    let (_tmp, mut store) = fresh_store();

    // A handful of edges so the planner reasons about real rows, not an empty
    // table (where a full scan can look cheaper than any index).
    for i in 0..8 {
        store
            .upsert_edge(&EdgeAssertion::declared(
                ArtifactId::new(format!("sym::a{i}")),
                ArtifactId::new(format!("sym::b{i}")),
                EdgeKind::Calls,
                EdgeSource::LanguageAdapter,
            ))
            .unwrap();
    }

    let plan = |where_order: &str| -> String {
        let conn = store.connection();
        let sql = format!("EXPLAIN QUERY PLAN SELECT * FROM edge_assertions {where_order}");
        let mut stmt = conn.prepare(&sql).unwrap();
        let details: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        details.join(" | ")
    };

    for (where_order, idx) in [
        (
            "WHERE kind = 'Calls' ORDER BY id",
            "idx_edge_assertions_kind_ord",
        ),
        (
            "WHERE from_id = 'sym::a0' ORDER BY id",
            "idx_edge_assertions_from_ord",
        ),
        (
            "WHERE to_id = 'sym::b0' ORDER BY id",
            "idx_edge_assertions_to_ord",
        ),
    ] {
        let p = plan(where_order);
        assert!(
            p.contains(idx),
            "`{where_order}` should use composite index {idx}; plan was: {p}"
        );
        assert!(
            !p.contains("TEMP B-TREE"),
            "`{where_order}` must not sort (composite index gives id order); plan was: {p}"
        );
    }
}

#[test]
fn file_index_upserts_and_reads_back_hash() {
    let (_tmp, mut store) = fresh_store();
    let entry = FileIndexEntry {
        path: "docs/a.md".into(),
        hash: "deadbeef".into(),
        kind: "markdown".into(),
        indexed_at: "2026-05-19T00:00:00Z".into(),
        index_generation: 1,
    };
    store.upsert_file_index(&entry).unwrap();

    let again = FileIndexEntry {
        hash: "newhash".into(),
        index_generation: 2,
        ..entry.clone()
    };
    store.upsert_file_index(&again).unwrap();
    assert_eq!(
        store.get_file_hash("docs/a.md").unwrap().as_deref(),
        Some("newhash")
    );
    assert!(store.get_file_hash("missing.md").unwrap().is_none());
}

#[test]
fn evidence_can_round_trip_every_kind() {
    let (_tmp, mut store) = fresh_store();
    use graphity_core::EvidenceKind;
    for (idx, kind) in [
        EvidenceKind::DocSection,
        EvidenceKind::DartDocComment,
        EvidenceKind::DartTestCall,
        EvidenceKind::DartGroupCall,
        EvidenceKind::Import,
        EvidenceKind::GitDiff,
    ]
    .iter()
    .enumerate()
    {
        let id = ArtifactId::new(format!("ev::{idx}"));
        let artifact = ArtifactId::new(format!("a::{idx}"));
        let ev = Evidence {
            id: id.clone(),
            artifact_id: artifact.clone(),
            kind: *kind,
            path: None,
            start_line: None,
            end_line: None,
            snippet: None,
            hash: None,
            metadata_json: None,
        };
        store.upsert_evidence(&ev).unwrap();
        let listed = store.list_evidence_for_artifact(&artifact).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, *kind);
    }
}

#[test]
fn edges_can_round_trip_every_kind_and_source_and_status() {
    let (_tmp, mut store) = fresh_store();
    use graphity_core::{EdgeAssertion, EdgeKind, EdgeSource};
    let kinds = [
        EdgeKind::Contains,
        EdgeKind::Imports,
        EdgeKind::Documents,
        EdgeKind::DeclaresImplementation,
        EdgeKind::DeclaresVerification,
    ];
    let sources = [
        EdgeSource::Filesystem,
        EdgeSource::LanguageAdapter,
        EdgeSource::Markdown,
        EdgeSource::ExternalManifest,
        EdgeSource::GitDiff,
    ];
    for (idx, kind) in kinds.iter().enumerate() {
        let mut edge = EdgeAssertion::declared(
            ArtifactId::new(format!("from-{idx}")),
            ArtifactId::new(format!("to-{idx}")),
            *kind,
            sources[idx % sources.len()],
        );
        // Toggle status to Deprecated to cover both states.
        if idx % 2 == 0 {
            edge.status = graphity_core::EdgeStatus::Deprecated;
        }
        store.upsert_edge(&edge).unwrap();
        let reloaded = store.list_edges_by_kind(*kind).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].kind, *kind);
    }
    let all = store.list_all_edges().unwrap();
    assert_eq!(all.len(), kinds.len());
}

#[test]
fn list_all_nodes_returns_every_inserted_kind() {
    let (_tmp, mut store) = fresh_store();
    use graphity_core::NodeKind;
    let kinds = [
        NodeKind::File,
        NodeKind::Requirement,
        NodeKind::AcceptanceCriterion,
        NodeKind::Adr,
        NodeKind::DocSection,
        NodeKind::DartClass,
        NodeKind::DartMethod,
        NodeKind::DartFunction,
        NodeKind::DartConstructor,
        NodeKind::TestCase,
        NodeKind::TestGroup,
        NodeKind::DartProvider,
        NodeKind::Route,
        NodeKind::Storage,
        NodeKind::BusinessCandidate,
        NodeKind::SwiftClass,
        NodeKind::SwiftStruct,
        NodeKind::SwiftEnum,
        NodeKind::SwiftProtocol,
        NodeKind::SwiftMethod,
        NodeKind::SwiftFunction,
        NodeKind::SwiftInitializer,
        NodeKind::GoStruct,
        NodeKind::GoInterface,
        NodeKind::GoMethod,
        NodeKind::GoFunction,
        NodeKind::PythonModule,
        NodeKind::PythonClass,
        NodeKind::PythonFunction,
        NodeKind::PythonMethod,
        NodeKind::TypescriptModule,
        NodeKind::TypescriptClass,
        NodeKind::TypescriptInterface,
        NodeKind::TypescriptEnum,
        NodeKind::TypescriptFunction,
        NodeKind::TypescriptMethod,
        NodeKind::JavaPackage,
        NodeKind::JavaClass,
        NodeKind::JavaInterface,
        NodeKind::JavaEnum,
        NodeKind::JavaMethod,
        NodeKind::JavaConstructor,
    ];
    for (idx, kind) in kinds.iter().enumerate() {
        let mut node = Node::new(ArtifactId::new(format!("n::{idx}")), *kind);
        node.name = Some(format!("{kind:?}"));
        store.upsert_node(&node).unwrap();
    }
    let all = store.list_all_nodes().unwrap();
    assert_eq!(all.len(), kinds.len());
}

#[test]
fn decode_error_surfaces_when_raw_sql_writes_unknown_kind() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("graph.db");
    {
        let mut store = Store::open(&db_path).unwrap();
        store.migrate().unwrap();
    }
    // Use a separate rusqlite connection to inject an invalid kind.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute(
        "INSERT INTO nodes (id, kind) VALUES ('bad', 'martian_kind')",
        [],
    )
    .unwrap();
    drop(conn);

    let store = Store::open(&db_path).unwrap();
    let err = store
        .find_node(&ArtifactId::new("bad"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("martian_kind") || err.contains("unknown node kind"));
}

#[test]
fn decode_error_for_edge_kind_when_raw_sql_writes_unknown_value() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("graph.db");
    {
        let mut store = Store::open(&db_path).unwrap();
        store.migrate().unwrap();
    }
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute(
        "INSERT INTO edge_assertions (id, from_id, to_id, kind, source, certainty, status, confidence) \
         VALUES ('e', 'a', 'b', 'mystery_kind', 'filesystem', 'fact', 'confirmed', 1.0)",
        [],
    )
    .unwrap();
    drop(conn);
    let store = Store::open(&db_path).unwrap();
    let err = store.list_all_edges().unwrap_err().to_string();
    assert!(err.contains("mystery_kind") || err.contains("unknown edge kind"));
}

/// #137: `clear_indexer_outputs` deletes only the rows an indexer owns
/// (`nodes` / `edge_assertions` carry an `indexer` column). It must NOT
/// re-sweep orphaned `symbol_ranges` / `evidence` / `node_fts` — that
/// self-healing GC now happens once at the end of ingest via `sweep_orphans`,
/// so the per-indexer clear is cheap instead of a full-table anti-join run N
/// times.
#[test]
fn clear_indexer_outputs_scopes_to_indexers_own_rows_and_leaves_orphans() {
    let (_tmp, mut store) = fresh_store();
    let mut node = Node::new(
        ArtifactId::new("dart_class::a.dart#Foo"),
        NodeKind::DartClass,
    );
    node.indexer = Some("dart_lightweight".into());
    store.upsert_node(&node).unwrap();

    let mut edge = EdgeAssertion::declared(
        ArtifactId::new("dart_class::a.dart#Foo"),
        ArtifactId::new("req::REQ-1"),
        EdgeKind::DeclaresImplementation,
        EdgeSource::ExternalManifest,
    );
    edge.indexer = Some("dart_lightweight".into());
    store.upsert_edge(&edge).unwrap();

    // `symbol_ranges` has no `indexer` column, so this row is only ever removed
    // by the orphan sweep (its `symbol_id` references the node just deleted).
    store
        .upsert_symbol_range(&SymbolRange {
            file_path: "a.dart".into(),
            symbol_id: ArtifactId::new("dart_class::a.dart#Foo"),
            start_line: 1,
            end_line: 10,
            symbol_kind: NodeKind::DartClass,
            qualified_name: "Foo".into(),
            parent_symbol_id: None,
        })
        .unwrap();

    store.clear_indexer_outputs("dart_lightweight").unwrap();

    // The indexer's own rows are gone.
    assert!(store
        .find_node(&ArtifactId::new("dart_class::a.dart#Foo"))
        .unwrap()
        .is_none());
    assert!(store
        .list_edges_by_kind(EdgeKind::DeclaresImplementation)
        .unwrap()
        .is_empty());
    // The now-orphaned symbol range SURVIVES the clear — `clear_indexer_outputs`
    // no longer sweeps orphans. It is reclaimed by `sweep_orphans` at ingest end.
    assert_eq!(
        store.list_symbol_ranges_for_file("a.dart").unwrap().len(),
        1,
        "clear must leave orphaned symbol ranges for the end-of-ingest sweep"
    );
    let removed = store.sweep_orphans().unwrap();
    assert!(
        removed >= 1,
        "sweep reclaims the orphaned symbol range; got {removed}"
    );
    assert!(
        store
            .list_symbol_ranges_for_file("a.dart")
            .unwrap()
            .is_empty(),
        "sweep must remove the orphaned symbol range"
    );
}

/// Re-indexing clears an indexer's nodes; the fulltext layer must not keep
/// referencing the deleted ids, or `fulltext_match` returns ghost node ids
/// that `find_node` can no longer resolve (issues.md #4). After #137 the
/// orphan sweep is deferred to `sweep_orphans` at the end of ingest, so a bare
/// `clear_indexer_outputs` leaves the stale fts row behind and the sweep is
/// what removes it.
#[test]
fn sweep_orphans_drops_orphaned_fulltext_rows_left_by_clear() {
    let (_tmp, mut store) = fresh_store();

    let mut kept = Node::new(
        ArtifactId::new("rust::keep.rs#kept"),
        NodeKind::RustFunction,
    );
    kept.indexer = Some("other_indexer".into());
    store.upsert_node(&kept).unwrap();

    let mut doomed = Node::new(
        ArtifactId::new("dart_class::a.dart#Ghost"),
        NodeKind::DartClass,
    );
    doomed.indexer = Some("dart_lightweight".into());
    store.upsert_node(&doomed).unwrap();

    store
        .rebuild_fulltext(&[
            FulltextRow {
                node_id: "rust::keep.rs#kept".into(),
                body: "kept body words".into(),
            },
            FulltextRow {
                node_id: "dart_class::a.dart#Ghost".into(),
                body: "ghost body words".into(),
            },
        ])
        .unwrap();

    // Clear deletes the doomed node but, post-#137, leaves its orphaned fts row.
    store.clear_indexer_outputs("dart_lightweight").unwrap();
    let hits = store.fulltext_match("\"ghost\"", 10).unwrap();
    assert!(
        !hits.is_empty(),
        "clear no longer sweeps fts; the orphan row survives until sweep_orphans: {hits:?}"
    );

    // The single end-of-ingest sweep reclaims it.
    store.sweep_orphans().unwrap();
    let hits = store.fulltext_match("\"ghost\"", 10).unwrap();
    assert!(
        hits.is_empty(),
        "sweep must drop orphaned fts rows: {hits:?}"
    );
    // The surviving indexer's content row must be untouched.
    let hits = store.fulltext_match("\"kept\"", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].node_id, "rust::keep.rs#kept");
}

/// #137: `sweep_orphans` is the single self-healing GC pass. It must remove
/// every orphaned `evidence` / `symbol_ranges` / `node_fts` row (whose
/// referenced id no longer exists in `nodes`) in one go, while leaving every
/// legitimate row that still resolves to a live node untouched.
#[test]
fn sweep_orphans_removes_every_orphan_kind_and_keeps_resolving_rows() {
    let (_tmp, mut store) = fresh_store();

    let mut live = Node::new(ArtifactId::new("rust::live.rs#f"), NodeKind::RustFunction);
    live.indexer = Some("rust_treesitter".into());
    store.upsert_node(&live).unwrap();

    // Legit rows that still resolve to the live node — must survive the sweep.
    {
        let conn = store.connection();
        conn.execute(
            "INSERT INTO evidence (id, artifact_id, kind) \
             VALUES ('ev-live', 'rust::live.rs#f', 'import')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO symbol_ranges (file_path, symbol_id, start_line, end_line, \
             symbol_kind, qualified_name) \
             VALUES ('live.rs', 'rust::live.rs#f', 1, 2, 'rust_function', 'f')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO node_fts (rowid, node_id, body) VALUES (1000, 'rust::live.rs#f', 'live body words')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fts_document (node_id, fts_rowid) VALUES ('rust::live.rs#f', 1000)",
            [],
        )
        .unwrap();
    }
    // Orphan rows referencing a node id that does NOT exist.
    seed_ghost_orphans(&store);
    assert_eq!(ghost_orphan_count(&store), 3);

    let removed = store.sweep_orphans().unwrap();
    assert_eq!(
        removed, 4,
        "sweep reclaims the 3 orphan rows plus their FTS mapping entry"
    );
    assert_eq!(ghost_orphan_count(&store), 0);

    // Resolving rows for the live node are untouched.
    let conn = store.connection();
    let live_ev: i64 = conn
        .query_row(
            "SELECT count(*) FROM evidence WHERE artifact_id = 'rust::live.rs#f'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let live_sr: i64 = conn
        .query_row(
            "SELECT count(*) FROM symbol_ranges WHERE symbol_id = 'rust::live.rs#f'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let live_ft: i64 = conn
        .query_row(
            "SELECT count(*) FROM node_fts WHERE node_id = 'rust::live.rs#f'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((live_ev, live_sr, live_ft), (1, 1, 1));
}

/// #137: an ingest calls `clear_indexer_outputs` once per indexer (≈20× on a
/// polyglot repo). Before the fix each clear re-scanned the whole `nodes`
/// table to find orphans — N× full-table anti-joins. Now the clears touch only
/// their own indexed rows and a single `sweep_orphans` at the end does the
/// orphan scan. On a 10 000-row `nodes` table this asserts the orphan rows
/// survive every one of the N clears (zero sweeps inside clears) and are
/// removed by exactly the one end-of-ingest sweep.
#[test]
fn ingest_clears_orphans_once_via_sweep_not_once_per_clear() {
    let (_tmp, mut store) = fresh_store();

    // 10k nodes spread across 20 indexers — the anti-join target the old code
    // walked once *per clear*. Chunked so it stays well under SQLite's 32k
    // bound-variable limit (3 cols × 1000 rows = 3000).
    const NODES: usize = 10_000;
    const INDEXERS: usize = 20;
    {
        let conn = store.connection();
        for start in (0..NODES).step_by(1000) {
            let mut chunk = String::from("INSERT INTO nodes (id, kind, indexer) VALUES ");
            for i in start..(start + 1000).min(NODES) {
                if i > start {
                    chunk.push(',');
                }
                chunk.push_str(&format!("('n{i}', 'rust_function', 'ix{}')", i % INDEXERS));
            }
            conn.execute_batch(&chunk).unwrap();
        }
    }
    seed_ghost_orphans(&store);
    assert_eq!(ghost_orphan_count(&store), 3);

    // Simulate `index_repository`'s per-indexer clears. Under the old behaviour
    // the first clear would already have swept (and dropped) all 3 orphans via
    // a 10k-row anti-join; here they must all survive every clear.
    for ix in 0..INDEXERS {
        store.clear_indexer_outputs(&format!("ix{ix}")).unwrap();
    }
    assert_eq!(
        ghost_orphan_count(&store),
        3,
        "clear_indexer_outputs must not sweep orphans — they survive all N clears"
    );

    // The single end-of-ingest sweep is what reclaims them (3 rows + the
    // FTS mapping entry).
    let removed = store.sweep_orphans().unwrap();
    assert_eq!(removed, 4);
    assert_eq!(ghost_orphan_count(&store), 0);
}

#[test]
fn decoding_a_corrupted_line_number_returns_an_error_not_silent_wrap() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("graph.db");
    {
        let mut store = Store::open(&db_path).expect("open store");
        store.migrate().expect("migrate");
        store
            .upsert_node(&Node::new(
                ArtifactId::new("req::REQ-CORRUPT"),
                NodeKind::Requirement,
            ))
            .unwrap();
    }
    // Open the DB directly to inject values SQLite is happy to store but that
    // do not fit in u32 — simulates a buggy producer writing the graph file.
    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.execute(
            "UPDATE nodes SET start_line = ?1, end_line = ?2 WHERE id = 'req::REQ-CORRUPT'",
            rusqlite::params![-1_i64, (u32::MAX as i64) + 1],
        )
        .unwrap();
    }

    let store = Store::open(&db_path).expect("reopen store");
    let err = store
        .find_node(&ArtifactId::new("req::REQ-CORRUPT"))
        .expect_err("decoder must reject out-of-range line numbers");
    let msg = format!("{err:#}");
    let msg_lc = msg.to_lowercase();
    assert!(
        msg_lc.contains("line") || msg_lc.contains("range") || msg_lc.contains("u32"),
        "unexpected error: {msg}"
    );
}

// ---------------------------------------------------------------------------
// Fulltext (FTS5) content layer — the search engine's BM25-ranked body index.
// ---------------------------------------------------------------------------

#[test]
fn fulltext_rebuild_then_match_ranks_bodies_by_bm25() {
    let (_tmp, mut store) = fresh_store();
    assert!(
        store.fulltext_available().expect("availability probe"),
        "after migrate() the FTS5 table must exist"
    );
    store
        .rebuild_fulltext(&[
            FulltextRow {
                node_id: "rust::a.rs::parse_sql_tables".into(),
                body: "advance past whole parens byte boundary panic fix".into(),
            },
            FulltextRow {
                node_id: "rust::b.rs::unrelated".into(),
                body: "completely different words about routing".into(),
            },
            FulltextRow {
                node_id: "doc::guide.md#搜索".into(),
                body: "错位 位竞 竞争 strategy notes".into(),
            },
        ])
        .expect("rebuild fulltext");

    // Single-token match hits exactly the body that contains it, best first.
    let hits = store
        .fulltext_match("\"boundary\"", 10)
        .expect("match boundary");
    assert_eq!(hits.len(), 1, "exactly one body mentions `boundary`");
    assert_eq!(hits[0].node_id, "rust::a.rs::parse_sql_tables");

    // AND expression must require all tokens.
    let hits = store
        .fulltext_match("\"byte\" \"boundary\" \"panic\"", 10)
        .expect("AND match");
    assert_eq!(hits.len(), 1);

    // Pre-tokenised CJK bigrams round-trip.
    let hits = store
        .fulltext_match("\"错位\" \"竞争\"", 10)
        .expect("cjk bigram match");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].node_id, "doc::guide.md#搜索");

    // Rebuild replaces all prior rows (no stale leftovers).
    store
        .rebuild_fulltext(&[FulltextRow {
            node_id: "rust::c.rs::fresh".into(),
            body: "fresh only".into(),
        }])
        .expect("second rebuild");
    let hits = store.fulltext_match("\"boundary\"", 10).expect("match");
    assert!(hits.is_empty(), "old rows must be gone after rebuild");
}

#[test]
fn repeated_fulltext_rebuilds_stay_queryable_after_optimize() {
    // Regression for issues3.md #138: every rebuild ends with an FTS5
    // `'optimize'` merge. Simulate many `graphity index` runs and assert the
    // content layer keeps returning correct, single-hit matches — i.e. the
    // optimize step neither errors nor corrupts the segment merge.
    let (_tmp, mut store) = fresh_store();
    for generation in 0..8 {
        let body = format!("generation {generation} unique boundary marker");
        let inserted = store
            .rebuild_fulltext(&[
                FulltextRow {
                    node_id: format!("rust::a.rs::gen{generation}"),
                    body,
                },
                FulltextRow {
                    node_id: "rust::b.rs::stable".into(),
                    body: "stable routing words".into(),
                },
            ])
            .expect("rebuild fulltext with optimize");
        assert_eq!(inserted, 2, "both non-empty bodies indexed each pass");

        let hits = store
            .fulltext_match("\"boundary\"", 10)
            .expect("match after optimize");
        assert_eq!(hits.len(), 1, "exactly one body mentions `boundary`");
        assert_eq!(hits[0].node_id, format!("rust::a.rs::gen{generation}"));
    }
}

#[test]
fn fulltext_match_is_unavailable_not_an_error_on_a_pre_fts_database() {
    // A database that never ran migration 003 (e.g. created by an older
    // binary) has no `node_fts`. Read commands must degrade ("no content
    // layer"), never crash. `Store::open` without `migrate()` gives exactly
    // that shape.
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("graph.db");
    let store = Store::open(&path).expect("open pre-fts db");
    assert!(
        !store.fulltext_available().expect("probe"),
        "node_fts absent → content layer unavailable"
    );
}

// ---------------------------------------------------------------------------
// Bulk write session (single-transaction indexing)
// ---------------------------------------------------------------------------

/// Indexing upserts hundreds of thousands of rows. In autocommit mode every
/// statement is its own WAL commit (pwrite + lock churn → the django 99s
/// profile was dominated by pread/pwrite/fsync). A bulk session must turn the
/// whole ingest into ONE transaction, while staying idempotent (double begin /
/// double commit are no-ops, not errors).
#[test]
fn bulk_session_wraps_upserts_in_one_transaction() {
    let (_tmp, mut store) = fresh_store();

    store.begin_bulk().expect("begin bulk");
    assert!(
        !store.connection().is_autocommit(),
        "begin_bulk must open a real transaction"
    );
    // Nested begin must be a no-op, not "cannot start a transaction".
    store.begin_bulk().expect("nested begin is a no-op");

    let node = Node::new(ArtifactId::new("sym::a.rs#alpha"), NodeKind::CFunction);
    store.upsert_node(&node).expect("upsert inside bulk");

    store.commit_bulk().expect("commit bulk");
    assert!(
        store.connection().is_autocommit(),
        "commit_bulk must return to autocommit"
    );
    store.commit_bulk().expect("double commit is a no-op");

    let found = store.find_node(&node.id).expect("query").expect("exists");
    assert_eq!(found.id, node.id);
}

/// The repository helpers that used to open their own `BEGIN` (clear,
/// fulltext rebuild, SCIP suppression) must compose inside a bulk session
/// instead of failing with "cannot start a transaction within a transaction".
#[test]
fn internal_write_helpers_compose_inside_bulk_session() {
    let (_tmp, mut store) = fresh_store();

    let mut node = Node::new(ArtifactId::new("sym::b.rs#beta"), NodeKind::CFunction);
    node.indexer = Some("tree_sitter".into());
    node.source_file = Some("b.rs".into());
    store.upsert_node(&node).expect("seed node");

    store.begin_bulk().expect("begin bulk");
    store
        .clear_indexer_outputs("tree_sitter")
        .expect("clear inside bulk session");
    store
        .rebuild_fulltext(&[FulltextRow {
            node_id: "sym::b.rs#beta".into(),
            body: "beta body".into(),
        }])
        .expect("fulltext rebuild inside bulk session");
    store
        .delete_precision_edges_for_files_except(&["b.rs".into()], "scip")
        .expect("suppression inside bulk session");
    store.commit_bulk().expect("commit");

    assert!(
        store.find_node(&node.id).expect("query").is_none(),
        "clear_indexer_outputs must have removed the seeded node"
    );
}

/// An error mid-session must not leave the connection stuck inside a failed
/// transaction: rollback_bulk restores autocommit so later writes succeed.
#[test]
fn rollback_bulk_discards_the_session_and_restores_autocommit() {
    let (_tmp, mut store) = fresh_store();

    store.begin_bulk().expect("begin");
    let node = Node::new(ArtifactId::new("sym::c.rs#gamma"), NodeKind::CFunction);
    store.upsert_node(&node).expect("upsert");
    store.rollback_bulk().expect("rollback");

    assert!(store.connection().is_autocommit(), "back to autocommit");
    assert!(
        store.find_node(&node.id).expect("query").is_none(),
        "rolled-back rows must be gone"
    );
    store
        .rollback_bulk()
        .expect("rollback outside session is a no-op");
}

/// Large graphs (django: 229 MB graph.db) thrash the default 2 MB page cache:
/// profiles showed pread + BtreeTableMoveto dominating. Opening the store
/// must provision an indexing-grade page cache and mmap window.
#[test]
fn open_configures_page_cache_and_mmap_for_large_graphs() {
    let (_tmp, store) = fresh_store();
    let cache: i64 = store
        .connection()
        .query_row("PRAGMA cache_size", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cache, -65536, "expect 64 MiB page cache, got {cache}");
    let mmap: i64 = store
        .connection()
        .query_row("PRAGMA mmap_size", [], |r| r.get(0))
        .unwrap();
    assert!(
        mmap >= 1 << 28,
        "expect a ≥256 MiB mmap window for read paths, got {mmap}"
    );
}
