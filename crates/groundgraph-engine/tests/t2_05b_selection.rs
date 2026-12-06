//! T2.05.B independent checks of conservative test selection and drift.
use groundgraph_engine::intelligence::{drift, select_tests, GEdge, GNode, Graph};

fn node(id: &str, kind: &str, path: &str, hash: Option<&str>) -> GNode {
    GNode {
        id: id.into(),
        source_id: "s".into(),
        path: Some(path.into()),
        name: Some(id.into()),
        kind: kind.into(),
        content_hash: hash.map(str::to_string),
    }
}
fn edge(id: &str, from: &str, to: &str, kind: &str, cert: &str) -> GEdge {
    GEdge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        kind: kind.into(),
        certainty: cert.into(),
    }
}

#[test]
fn more_than_500_linked_tests_are_not_silently_truncated_without_fallback() {
    let mut g = Graph::default();
    let code = node("code", "rust_function", "src/a.rs", Some("h"));
    g.nodes.insert(code.id.clone(), code);
    for i in 0..600 {
        let id = format!("t{i}");
        g.nodes
            .insert(id.clone(), node(&id, "test_case", "tests/t.rs", Some("x")));
        g.edges
            .push(edge(&format!("e{i}"), &id, "code", "calls", "fact"));
    }
    let sel = select_tests(&g, &["src/a.rs".to_string()], false);
    assert!(
        sel.candidates.len() == 600 || sel.fallback_full_suite,
        "{} of 600 linked tests returned and no full-suite fallback",
        sel.candidates.len()
    );
}

#[test]
fn tests_beyond_depth_four_or_unlinked_force_fallback_and_candidates_are_labelled() {
    let mut g = Graph::default();
    for (id, kind, path) in [
        ("code", "rust_function", "src/a.rs"),
        ("m1", "rust_function", "src/m1.rs"),
        ("m2", "rust_function", "src/m2.rs"),
        ("m3", "rust_function", "src/m3.rs"),
        ("m4", "rust_function", "src/m4.rs"),
        ("t", "test_case", "tests/t.rs"),
        ("lonely", "rust_function", "src/lonely.rs"),
        ("t0", "test_case", "tests/t0.rs"),
    ] {
        g.nodes.insert(id.into(), node(id, kind, path, Some("h")));
    }
    for (i, (a, b)) in [
        ("code", "m1"),
        ("m1", "m2"),
        ("m2", "m3"),
        ("m3", "m4"),
        ("m4", "t"),
    ]
    .iter()
    .enumerate()
    {
        g.edges.push(edge(&format!("e{i}"), a, b, "calls", "fact"));
    }
    let sel = select_tests(&g, &["src/a.rs".into()], false);
    assert!(
        sel.candidates.is_empty() && sel.fallback_full_suite,
        "5-hop test must not be selected silently"
    );
    let sel = select_tests(&g, &["src/lonely.rs".into(), "src/zzz.rs".into()], false);
    assert!(sel.fallback_full_suite && sel.unindexed_paths == ["src/zzz.rs"]);
    // candidate-only link is labelled candidate, never fact
    g.edges
        .push(edge("c1", "t0", "lonely", "references", "candidate"));
    let sel = select_tests(&g, &["src/lonely.rs".into()], false);
    assert_eq!(sel.candidates[0].certainty, "candidate");
    // path spellings that do not match the index must fall back, not select nothing quietly
    for p in ["./src/a.rs", "src//a.rs", "../src/a.rs", "SRC/A.RS", ""] {
        let sel = select_tests(&g, &[p.to_string()], false);
        assert!(
            sel.fallback_full_suite,
            "path spelling {p:?} silently accepted"
        );
    }
}

#[test]
fn drift_flags_one_sided_change_and_does_not_panic_on_empty_inputs() {
    let mut base = Graph::default();
    let mut live = Graph::default();
    for g in [&mut base, &mut live] {
        g.nodes
            .insert("r".into(), node("r", "doc_section", "REQ.md", Some("rh")));
        g.nodes.insert(
            "c".into(),
            node("c", "rust_function", "src/a.rs", Some("ch")),
        );
    }
    base.nodes.get_mut("r").unwrap().name = Some("R1 Login".into());
    live.nodes.get_mut("r").unwrap().name = Some("R1 Login".into());
    base.edges.push(edge("e", "r", "c", "references", "fact"));
    live.nodes.get_mut("c").unwrap().content_hash = Some("ch2".into());
    let d = drift(&base, &live);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].kind, "implementation_changed");
    // linked node gone
    live.nodes.remove("c");
    assert_eq!(drift(&base, &live)[0].kind, "linked_node_removed");
    assert!(drift(&Graph::default(), &Graph::default()).is_empty());
}

/// Minor: a requirement deleted from the live graph while it had links in the
/// baseline is silent (a review prompt is expected, not silence).
#[test]
fn drift_reports_a_deleted_requirement() {
    let mut base = Graph::default();
    let mut live = Graph::default();
    base.nodes
        .insert("r".into(), node("r", "doc_section", "REQ.md", Some("rh")));
    base.nodes.get_mut("r").unwrap().name = Some("R1 Login".into());
    base.nodes.insert(
        "c".into(),
        node("c", "rust_function", "src/a.rs", Some("ch")),
    );
    live.nodes.insert(
        "c".into(),
        node("c", "rust_function", "src/a.rs", Some("ch")),
    );
    base.edges.push(edge("e", "r", "c", "references", "fact"));
    assert!(
        !drift(&base, &live).is_empty(),
        "removed requirement produced no drift finding"
    );
}
