//! T2.05.A (R17/V17): traceability coverage, drift, conservative test selection,
//! architecture and security checks. Pure-graph tests plus an indexed e2e.
use groundgraph_engine::intelligence::*;

fn n(id: &str, kind: &str, path: &str, name: &str, hash: &str) -> GNode {
    GNode {
        id: id.into(),
        source_id: "s".into(),
        path: Some(path.into()),
        name: Some(name.into()),
        kind: kind.into(),
        content_hash: Some(hash.into()),
    }
}
fn e(id: &str, from: &str, to: &str, kind: &str, cert: &str) -> GEdge {
    GEdge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        kind: kind.into(),
        certainty: cert.into(),
    }
}
fn graph(nodes: Vec<GNode>, edges: Vec<GEdge>) -> Graph {
    Graph {
        nodes: nodes.into_iter().map(|x| (x.id.clone(), x)).collect(),
        edges,
        truncated: false,
    }
}

fn fixture() -> Graph {
    graph(
        vec![
            n("r1", "doc_section", "docs/req.md", "R1 Retry", "h-r1"),
            n("r2", "doc_section", "docs/req.md", "R2 Audit log", "h-r2"),
            n("r3", "doc_section", "docs/req.md", "R3 Export", "h-r3"),
            n("r4", "doc_section", "docs/req.md", "R4 Throttle", "h-r4"),
            n("plain", "doc_section", "docs/req.md", "Introduction", "h-p"),
            n("c1", "rust_function", "src/retry.rs", "retry", "h-c1"),
            n("c2", "rust_function", "src/audit.rs", "audit", "h-c2"),
            n(
                "c4",
                "rust_function",
                "src/auth/throttle.rs",
                "throttle",
                "h-c4",
            ),
            n("t1", "test_case", "tests/retry.rs", "retry_works", "h-t1"),
            n("u1", "rust_function", "src/ui/view.rs", "render", "h-u1"),
        ],
        vec![
            e("e1", "r1", "c1", "declares_implementation", "declared"),
            e("e2", "r1", "t1", "declares_verification", "declared"),
            e("e3", "t1", "c1", "calls", "fact"),
            e("e4", "r2", "c2", "references", "candidate"),
            e("e5", "r4", "c4", "declares_implementation", "fact"),
            e("e6", "u1", "c4", "imports", "fact"),
            e("e7", "u1", "c2", "calls", "candidate"),
        ],
    )
}

#[test]
fn requirement_id_detection_is_strict() {
    for ok in ["R1", "R01 Retry", "REQ-12: x", "FR_3"] {
        assert!(is_requirement_id(ok), "{ok}");
    }
    for bad in ["Introduction", "r1", "R", "R1x", "TOOLONGID1", "1R", ""] {
        assert!(!is_requirement_id(bad), "{bad}");
    }
}

#[test]
fn traceability_separates_traced_partial_candidate_and_missing() {
    let r = traceability(&fixture());
    assert_eq!((r.total, r.traced, r.partial, r.missing), (4, 1, 2, 1));
    let by = |id: &str| r.findings.iter().find(|f| f.requirement_id == id).unwrap();
    assert_eq!(by("r1").status, "traced");
    assert_eq!(by("r1").edge_ids, vec!["e1", "e2"]);
    // candidate-only link never counts as implemented or verified
    assert_eq!(by("r2").status, "partial");
    assert!(by("r2").candidate_only);
    assert_eq!(by("r2").missing, vec!["implementation", "verification"]);
    // implementation but no verification
    assert_eq!(by("r4").status, "partial");
    assert_eq!(by("r4").missing, vec!["verification"]);
    assert_eq!(by("r3").status, "missing");
    assert!(by("r3").note.contains("not a passing test"));
    // gaps are listed before traced items
    assert_eq!(r.findings.last().unwrap().status, "traced");
}

#[test]
fn drift_flags_one_sided_changes_and_removals() {
    let base = fixture();
    let mut live = fixture();
    live.nodes.get_mut("c1").unwrap().content_hash = Some("h-c1-new".into()); // code changed, req not
    live.nodes.get_mut("r4").unwrap().content_hash = Some("h-r4-new".into()); // req changed, code not
    live.nodes.remove("t1"); // linked test removed
    let d = drift(&base, &live);
    let has = |k: &str, r: &str, node: &str| {
        d.iter()
            .any(|f| f.kind == k && f.requirement_id == r && f.node_id == node)
    };
    assert!(has("implementation_changed", "r1", "c1"), "{d:?}");
    assert!(has("linked_node_removed", "r1", "t1"));
    assert!(has("requirement_changed", "r4", "c4"));
    assert!(
        d.iter().all(|f| !f.edge_id.is_empty()),
        "every finding cites an edge"
    );
    // identical graphs: no drift; both sides changed: not reported as one-sided
    assert!(drift(&base, &fixture()).is_empty());
    let mut both = fixture();
    both.nodes.get_mut("c4").unwrap().content_hash = Some("x".into());
    both.nodes.get_mut("r4").unwrap().content_hash = Some("y".into());
    assert!(drift(&base, &both).iter().all(|f| f.requirement_id != "r4"));
}

#[test]
fn test_selection_is_conservative_with_evidence_and_fallbacks() {
    let g = fixture();
    let s = select_tests(&g, &["src/retry.rs".to_string()], false);
    assert_eq!(s.candidates.len(), 1);
    assert_eq!(s.candidates[0].test_node_id, "t1");
    assert_eq!(s.candidates[0].certainty, "fact");
    assert!(
        !s.candidates[0].edge_ids.is_empty(),
        "evidence path required"
    );
    assert!(!s.fallback_full_suite, "{:?}", s.fallback_reasons);
    // a changed test file selects itself
    let s = select_tests(&g, &["tests/retry.rs".to_string()], false);
    assert_eq!(s.candidates[0].test_node_id, "t1");
    // no linked test -> full-suite fallback (never an empty "all clear")
    let s = select_tests(&g, &["src/audit.rs".to_string()], false);
    assert!(s.candidates.is_empty() && s.fallback_full_suite);
    // unknown path, stale index, empty input all force fallback
    assert!(select_tests(&g, &["src/new.rs".to_string()], false).fallback_full_suite);
    assert!(select_tests(&g, &["src/retry.rs".to_string()], true).fallback_full_suite);
    assert!(select_tests(&g, &[], false).fallback_full_suite);
    // candidate-certainty path is marked candidate, not fact
    let mut g2 = fixture();
    g2.edges.push(e("e9", "t1", "u1", "calls", "candidate"));
    let s = select_tests(&g2, &["src/ui/view.rs".to_string()], false);
    assert_eq!(s.candidates[0].certainty, "candidate");
    // a graph with no tests always falls back
    let none = graph(vec![n("a", "rust_function", "a.rs", "a", "h")], vec![]);
    assert!(select_tests(&none, &["a.rs".to_string()], false).fallback_full_suite);
}

#[test]
fn architecture_and_security_checks_use_owner_rules_only() {
    let g = fixture();
    let rules = Rules::parse(
        r#"{"layering":[{"name":"ui-must-not-use-auth","from_prefix":"src/ui/","forbidden_prefix":"src/auth/"}],
            "sensitive_prefixes":["src/auth/","src/audit"]}"#,
    )
    .unwrap();
    let v = architecture(&g, &rules);
    assert_eq!(v.len(), 1);
    assert_eq!(
        (v[0].edge_id.as_str(), v[0].certainty.as_str()),
        ("e6", "fact")
    );
    let sec = security(&g, &rules);
    let ids: Vec<_> = sec.iter().map(|s| s.node_id.as_str()).collect();
    assert_eq!(ids, vec!["c2", "c4"], "no test within two hops of either");
    assert!(sec[0].note.contains("not proof"));
    // no rules -> no findings (nothing is invented)
    assert!(
        architecture(&g, &Rules::default()).is_empty()
            && security(&g, &Rules::default()).is_empty()
    );
    // rule validation fails closed
    for bad in [
        "{\"unknown\":1}",
        "{\"sensitive_prefixes\":[\"../x\"]}",
        "{\"sensitive_prefixes\":[\"/abs\"]}",
        "{\"layering\":[{\"name\":\"\",\"from_prefix\":\"a\",\"forbidden_prefix\":\"b\"}]}",
        "not json",
    ] {
        assert!(Rules::parse(bad).is_err(), "{bad}");
    }
}
