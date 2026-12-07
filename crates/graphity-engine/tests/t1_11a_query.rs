//! V11: workspace query scope and invalid input, using synthetic documents.
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::workspace_query::{
    get_source_evidence, impact_analysis, query_workspace, workspace_status, QueryRequest,
};
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;

#[test]
fn workspace_queries_intersect_project_and_source_and_exclude_foreign_workspace() {
    let home = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    for (root, text) in [
        (a.path(), "# Alpha\n\nquartz sentinel alpha\n"),
        (b.path(), "# Beta\n\nquartz sentinel beta\n"),
        (shared.path(), "# Shared\n\nquartz sentinel shared\n"),
        (foreign.path(), "# Foreign\n\nquartz sentinel foreign\n"),
    ] {
        std::fs::write(root.join("guide.md"), text).unwrap();
    }
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("primary", "Primary").unwrap();
    let other = registry.create_workspace("other", "Other").unwrap();
    registry.add_project(&ws.id, "first", "First").unwrap();
    registry.add_project(&ws.id, "second", "Second").unwrap();
    for (workspace, project, alias, root) in [
        (&ws, Some("first"), "a", a.path()),
        (&ws, Some("second"), "b", b.path()),
        (&ws, None, "shared", shared.path()),
        (&other, None, "foreign", foreign.path()),
    ] {
        let source = registry
            .add_source(
                &workspace.id,
                project,
                alias,
                root,
                SourceKind::Documentation,
            )
            .unwrap();
        let mut store = Store::open(registry.workspace_db_path(workspace)).unwrap();
        store.migrate().unwrap();
        ingest_structural(
            &mut store,
            &source.id,
            &source.root_path,
            &IngestOptions::default(),
        )
        .unwrap();
    }
    let mut request = QueryRequest::new("primary", "quartz sentinel");
    let registry_db = rusqlite::Connection::open(home.path().join("registry.sqlite")).unwrap();
    registry_db
        .execute(
            "UPDATE workspace SET db_path=?1 WHERE workspace_id=?2",
            rusqlite::params![registry.workspace_db_path(&other).to_string_lossy(), ws.id],
        )
        .unwrap();
    assert!(
        query_workspace(&registry, &request).is_err(),
        "foreign database path must fail closed"
    );
    registry_db
        .execute(
            "UPDATE workspace SET db_path=?1 WHERE workspace_id=?2",
            rusqlite::params![ws.db_path, ws.id],
        )
        .unwrap();
    let all = query_workspace(&registry, &request).unwrap();
    assert_eq!(all.results.len(), 3);
    let first_id = all
        .results
        .iter()
        .find(|r| r.name.as_deref() == Some("Alpha"))
        .unwrap()
        .node_id
        .clone();
    let second_id = all
        .results
        .iter()
        .find(|r| r.name.as_deref() == Some("Beta"))
        .unwrap()
        .node_id
        .clone();
    let exact = query_workspace(&registry, &QueryRequest::new("primary", &first_id)).unwrap();
    assert!(exact
        .results
        .iter()
        .any(|result| result.node_id == first_id));
    let source_a = registry.resolve_source("primary", "a").unwrap();
    let imposter = format!("{}::000-imposter", source_a.id);
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph
        .connection()
        .execute(
            "INSERT INTO nodes(id,kind,source_id,name) VALUES(?1,'doc_section',?2,?3)",
            rusqlite::params![imposter, source_a.id, first_id],
        )
        .unwrap();
    let mut exact_request = QueryRequest::new("primary", &first_id);
    exact_request.limit = 1;
    assert_eq!(
        query_workspace(&registry, &exact_request).unwrap().results[0].node_id,
        first_id
    );
    let edge = groundgraph_core::EdgeAssertion::declared(
        groundgraph_core::ArtifactId::new(first_id.clone()),
        groundgraph_core::ArtifactId::new(second_id.clone()),
        groundgraph_core::EdgeKind::References,
        groundgraph_core::EdgeSource::Markdown,
    );
    let edge_id = edge.id.to_string();
    graph.upsert_edges_bulk(&[edge]).unwrap();
    graph
        .connection()
        .execute(
            "UPDATE edge_assertions SET source_id=?1 WHERE id=?2",
            rusqlite::params![registry.resolve_source("primary", "a").unwrap().id, edge_id],
        )
        .unwrap();
    let shared_id = all
        .results
        .iter()
        .find(|r| r.name.as_deref() == Some("Shared"))
        .unwrap()
        .node_id
        .clone();
    let supported = groundgraph_core::EdgeAssertion::declared(
        groundgraph_core::ArtifactId::new(first_id.clone()),
        groundgraph_core::ArtifactId::new(shared_id),
        groundgraph_core::EdgeKind::References,
        groundgraph_core::EdgeSource::Markdown,
    );
    let supported_id = supported.id.to_string();
    graph.upsert_edges_bulk(&[supported]).unwrap();
    let claim = groundgraph_store::reconciliation::ClaimInput {
        subject_id: first_id,
        edge_id: Some(supported_id.clone()),
        predicate: "reference".into(),
        value_json: "true".into(),
        scope: "fixture".into(),
        unit: None,
        revision: None,
        method: groundgraph_store::reconciliation::ClaimMethod::Explicit,
    };
    for alias in ["a", "b"] {
        let src = registry.resolve_source("primary", alias).unwrap();
        let (artifact_id, content_hash): (String, String) = graph
            .connection()
            .query_row(
                "SELECT id,content_hash FROM nodes WHERE source_id=?1 AND kind='file' LIMIT 1",
                [&src.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        graph
            .record_claim(
                &claim,
                &groundgraph_store::reconciliation::EvidenceInput {
                    id: format!("proof-{alias}"),
                    source_id: src.id,
                    relative_path: "guide.md".into(),
                    artifact_id,
                    revision: None,
                    locator: "line:1".into(),
                    content_hash,
                    extractor_version: "fixture".into(),
                    kind: groundgraph_core::EvidenceKind::DocSection,
                },
            )
            .unwrap();
    }
    assert!(query_workspace(&registry, &request)
        .unwrap()
        .edges
        .iter()
        .any(|edge| edge.id == edge_id));
    request.limit = 1;
    let limited = query_workspace(&registry, &request).unwrap();
    assert_eq!(limited.results.len(), 1);
    assert!(limited.truncated);
    let cursor = limited.next_cursor.clone().unwrap();
    request.cursor = Some(cursor.clone());
    let second_page = query_workspace(&registry, &request).unwrap();
    assert_ne!(limited.results[0].node_id, second_page.results[0].node_id);
    request.project = Some("first".into());
    assert!(
        query_workspace(&registry, &request).is_err(),
        "cursor is bound to scope"
    );
    request.project = None;
    graph
        .connection()
        .execute(
            "UPDATE graph_state SET generation=generation+1 WHERE id=1",
            [],
        )
        .unwrap();
    assert!(
        query_workspace(&registry, &request).is_err(),
        "cursor is bound to generation"
    );
    request.cursor = None;
    request.limit = 30;
    assert!(all
        .results
        .iter()
        .all(|r| r.source_id != registry.resolve_source("other", "foreign").unwrap().id));
    request.project = Some("first".into());
    let first = query_workspace(&registry, &request).unwrap();
    assert_eq!(first.results.len(), 2); // project and shared source
    let impact = impact_analysis(
        &registry,
        "primary",
        Some("first"),
        None,
        &["guide.md".into()],
    )
    .unwrap();
    assert!(impact.partial);
    let hidden_source = registry.resolve_source("primary", "b").unwrap().id;
    assert!(impact
        .candidates
        .iter()
        .all(|node| node.source_id != hidden_source));
    assert!(!impact.candidates.is_empty());
    let source_a = registry.resolve_source("primary", "a").unwrap();
    let ids = ["seed", "middle", "tail"].map(|local| format!("{}::{local}", source_a.id));
    for (id, path) in ids.iter().zip(["seed.md", "middle.md", "tail.md"]) {
        graph
            .connection()
            .execute(
                "INSERT INTO nodes(id,kind,source_id,path) VALUES(?1,'doc_section',?2,?3)",
                rusqlite::params![id, source_a.id, path],
            )
            .unwrap();
    }
    for pair in ids.windows(2) {
        let edge = groundgraph_core::EdgeAssertion::declared(
            groundgraph_core::ArtifactId::new(&pair[0]),
            groundgraph_core::ArtifactId::new(&pair[1]),
            groundgraph_core::EdgeKind::References,
            groundgraph_core::EdgeSource::Markdown,
        );
        let id = edge.id.to_string();
        graph.upsert_edges_bulk(&[edge]).unwrap();
        graph
            .connection()
            .execute(
                "UPDATE edge_assertions SET source_id=?1 WHERE id=?2",
                rusqlite::params![source_a.id, id],
            )
            .unwrap();
    }
    let transitive = impact_analysis(
        &registry,
        "primary",
        Some("first"),
        None,
        &["seed.md".into()],
    )
    .unwrap();
    assert!(transitive
        .candidates
        .iter()
        .any(|c| c.node_id == ids[2] && c.method == "linked_candidate"));
    assert!(impact_analysis(&registry, "primary", None, None, &["../escape".into()]).is_err());
    let proof = first
        .edges
        .iter()
        .find(|edge| edge.id == supported_id)
        .unwrap();
    assert_eq!(proof.evidence_ids.len(), 1);
    assert!(proof.evidence_ids[0].contains("proof-a"));
    let visible_evidence = get_source_evidence(
        &registry,
        "primary",
        Some("first"),
        None,
        &proof.evidence_ids[0],
    )
    .unwrap();
    assert!(visible_evidence.partial);
    assert_eq!(visible_evidence.evidence.unwrap().relative_path, "guide.md");
    let hidden_id = format!(
        "{}::proof-b",
        registry.resolve_source("primary", "b").unwrap().id
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        std::fs::remove_file(a.path().join("guide.md")).unwrap();
        symlink(foreign.path().join("guide.md"), a.path().join("guide.md")).unwrap();
        let escaped = get_source_evidence(
            &registry,
            "primary",
            Some("first"),
            None,
            &proof.evidence_ids[0],
        )
        .unwrap();
        assert!(
            escaped.evidence.is_none(),
            "evidence must not return a path escaping its source"
        );
    }
    assert!(
        get_source_evidence(&registry, "primary", Some("first"), None, &hidden_id)
            .unwrap()
            .evidence
            .is_none()
    );
    assert!(
        first
            .edges
            .iter()
            .all(|edge| edge.from_id != second_id && edge.to_id != second_id),
        "edges to other projects must be hidden"
    );
    request.source = Some("b".into());
    assert!(query_workspace(&registry, &request)
        .unwrap()
        .results
        .is_empty());
    request.source = Some("foreign".into());
    assert!(query_workspace(&registry, &request).is_err());
    request.source = None;
    request.limit = 0;
    assert!(query_workspace(&registry, &request).is_err());
    request.limit = 30;
    request.workspace = "missing".into();
    assert!(query_workspace(&registry, &request).is_err());
    request.workspace = "primary".into();
    request.project = None;
    let source_a = registry.resolve_source("primary", "a").unwrap();
    graph.connection().execute("INSERT INTO dirty_journal(source_id,relative_path,reason) VALUES (?1,'guide.md','fixture failure')", [&source_a.id]).unwrap();
    let stale = query_workspace(&registry, &request).unwrap();
    assert_eq!(stale.freshness, "stale");
    assert!(stale.partial);
    request.source = Some("b".into());
    assert_eq!(
        query_workspace(&registry, &request).unwrap().freshness,
        "unknown"
    );
    request.source = None;
    request.max_depth = 4;
    assert!(query_workspace(&registry, &request).is_err());
    request.max_depth = 0;
    assert!(query_workspace(&registry, &request)
        .unwrap()
        .edges
        .is_empty());
    request.limit = 101;
    assert!(query_workspace(&registry, &request).is_err());
}

#[test]
fn query_marks_registered_source_stale_when_branch_changes() {
    let home = tempfile::tempdir().unwrap();
    let source_dir = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(source_dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run_git(&["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(
        source_dir.path().join("guide.md"),
        "# Guide\n\nquartz branch fixture\n",
    )
    .unwrap();
    run_git(&["add", "guide.md"]);
    run_git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "--quiet",
        "-m",
        "fixture",
    ]);
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("primary", "Primary").unwrap();
    let source = registry
        .add_source(
            &ws.id,
            None,
            "repo",
            source_dir.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();
    ingest_structural(
        &mut graph,
        &source.id,
        &source.root_path,
        &IngestOptions::default(),
    )
    .unwrap();
    let generation = graph.current_generation().unwrap();
    ingest_structural(
        &mut graph,
        &source.id,
        &source.root_path,
        &IngestOptions::default(),
    )
    .unwrap();
    assert_eq!(
        graph.current_generation().unwrap(),
        generation,
        "unchanged revision must not publish a generation"
    );
    let request = QueryRequest::new("primary", "quartz");
    let initial = query_workspace(&registry, &request).unwrap();
    assert_eq!(initial.freshness, "unknown");
    assert!(initial.results[0].revision.is_some());
    run_git(&["switch", "--quiet", "-c", "new-branch"]);
    let result = query_workspace(&registry, &request).unwrap();
    assert_eq!(result.freshness, "stale");
    assert!(result.partial);
}

#[test]
fn status_of_a_new_workspace_reports_no_index_without_creating_one() {
    let home = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("new", "New").unwrap();
    let status = workspace_status(&registry, "new", None, None).unwrap();
    assert!(!status.indexed);
    assert!(status.generation.is_none());
    assert!(status.partial);
    assert!(!registry.workspace_db_path(&ws).exists());
}

#[test]
fn explicit_bounded_freshness_check_distinguishes_current_and_changed_files() {
    let home = tempfile::tempdir().unwrap();
    let docs = tempfile::tempdir().unwrap();
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nquartz verify\n").unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("check", "Check").unwrap();
    let source = registry
        .add_source(&ws.id, None, "docs", docs.path(), SourceKind::Documentation)
        .unwrap();
    let mut graph = Store::open(registry.workspace_db_path_checked(&ws).unwrap()).unwrap();
    graph.migrate().unwrap();
    ingest_structural(
        &mut graph,
        &source.id,
        &source.root_path,
        &IngestOptions::default(),
    )
    .unwrap();
    let mut request = QueryRequest::new("check", "quartz");
    let unverified = query_workspace(&registry, &request).unwrap();
    assert_eq!(unverified.freshness, "unknown");
    assert!(unverified.partial);
    request.verify_freshness = true;
    let verified = query_workspace(&registry, &request).unwrap();
    assert_eq!(verified.freshness, "current");
    assert!(!verified.partial);
    assert_eq!(verified.coverage.checked_files, 1);
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nquartz changed\n").unwrap();
    let stale = query_workspace(&registry, &request).unwrap();
    assert_eq!(stale.freshness, "stale");
    assert!(stale.partial);
    std::fs::write(docs.path().join("guide.md"), "# Guide\n\nquartz verify\n").unwrap();
    std::fs::write(docs.path().join("new.md"), "new content").unwrap();
    assert_eq!(
        query_workspace(&registry, &request).unwrap().freshness,
        "stale"
    );
    std::fs::remove_file(docs.path().join("new.md")).unwrap();
    std::fs::write(docs.path().join("unsupported.bin"), b"unsupported").unwrap();
    let incomplete = query_workspace(&registry, &request).unwrap();
    assert_eq!(incomplete.freshness, "unknown");
    assert!(incomplete.partial);
    std::fs::remove_file(docs.path().join("unsupported.bin")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", docs.path().join("outside.md")).unwrap();
        let incomplete = query_workspace(&registry, &request).unwrap();
        assert_eq!(incomplete.freshness, "unknown");
        assert!(incomplete.partial);
    }
}
