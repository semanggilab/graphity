//! T3.05.A / V23 — on-demand graph export: SVG escaping, node cap, evidence
//! filter, and the "no automatic rendering" contract.

use std::path::Path;
use std::process::Command;

fn graphity() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_graphity"));
    c.env_remove("GRAPHITY_HOME");
    c
}

fn init_and_index(root: &Path) {
    let status = graphity().current_dir(root).arg("init").status().unwrap();
    assert!(status.success(), "init failed");
    std::fs::create_dir_all(root.join("docs")).unwrap();
    // Hostile label: the file name is legal on Linux and becomes a module
    // label in the export.
    std::fs::write(
        root.join("docs/evil<\"&x>.md"),
        "# evil<\"&x>\n<script>alert('pwned')</script> rollback policy\n",
    )
    .unwrap();
    std::fs::write(root.join("docs/plain.md"), "# plain\nhonest content\n").unwrap();
    let status = graphity().current_dir(root).arg("index").status().unwrap();
    assert!(status.success(), "index failed");
}

#[test]
fn svg_export_escapes_hostile_labels_and_is_script_free() {
    let root = tempfile::tempdir().unwrap();
    init_and_index(root.path());
    let out = root.path().join("export.svg");
    let status = graphity()
        .current_dir(root.path())
        .args(["graph", "--format", "svg"])
        .args(["--out"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "svg export failed");
    let svg = std::fs::read_to_string(&out).unwrap();

    assert!(svg.starts_with("<?xml"), "SVG document header present");
    // Hostile label must be escaped everywhere (the file name becomes the
    // file node label; the raw form must never appear).
    assert!(!svg.contains("<script>"), "raw script tag in SVG: {svg}");
    assert!(
        svg.contains("evil&lt;&quot;&amp;x&gt;"),
        "the escaped hostile label must be present: {svg}"
    );
    assert!(
        !svg.contains("evil<\"&x>"),
        "raw hostile label leaked: {svg}"
    );
    assert!(svg.contains("evil&lt;&quot;&amp;x&gt;"), "{svg}");
    // Inert by construction: no scripts, no foreign references, no event handlers.
    assert!(!svg.contains("<script"), "{svg}");
    assert!(!svg.contains("onclick"), "{svg}");
    // The SVG namespace identifier is the one permitted `http://` string.
    assert!(
        !svg.contains("xlink:href") && !svg.contains("<use"),
        "no external refs: {svg}"
    );
    assert_eq!(
        svg.matches("http://").count(),
        1,
        "only the xmlns may reference http: {svg}"
    );
    assert!(!svg.contains("https://"), "no external refs: {svg}");
}

#[test]
fn svg_export_honours_the_node_cap_and_shows_truncation() {
    let root = tempfile::tempdir().unwrap();
    init_and_index(root.path());
    let out = root.path().join("capped.svg");
    let status = graphity()
        .current_dir(root.path())
        .args(["graph", "--format", "svg", "--max-nodes", "2"])
        .args(["--out"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let svg = std::fs::read_to_string(&out).unwrap();
    let rects = svg.matches("<rect").count();
    assert!(rects <= 2, "node cap is hard: {rects} rects in {svg}");
    assert!(
        svg.contains("graph exceeded max_nodes"),
        "truncation must be visible in the image: {svg}"
    );
}

#[test]
fn evidence_annotations_are_opt_in_and_content_free() {
    let root = tempfile::tempdir().unwrap();
    init_and_index(root.path());

    let default_out = root.path().join("default.json");
    let status = graphity()
        .current_dir(root.path())
        .args(["graph", "--format", "json"])
        .args(["--out"])
        .arg(&default_out)
        .status()
        .unwrap();
    assert!(status.success());
    let default_json = std::fs::read_to_string(&default_out).unwrap();
    assert!(
        !default_json.contains("evidence_counts"),
        "evidence annotations must be opt-in: {default_json}"
    );

    let with_evidence = root.path().join("evidence.json");
    let status = graphity()
        .current_dir(root.path())
        .args(["graph", "--format", "json", "--include-evidence"])
        .args(["--out"])
        .arg(&with_evidence)
        .status()
        .unwrap();
    assert!(status.success());
    let evidence_json = std::fs::read_to_string(&with_evidence).unwrap();
    assert!(
        evidence_json.contains("evidence_counts"),
        "opt-in annotations present: {evidence_json}"
    );
    // Annotation payloads are counters, not excerpts: the note text from the
    // indexed docs must never appear under the evidence key.
    let value: serde_json::Value = serde_json::from_str(&evidence_json).unwrap();
    let counts = value
        .get("evidence_counts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for c in &counts {
        let serialized = c.to_string();
        assert!(
            !serialized.contains("rollback"),
            "evidence annotation carries content: {serialized}"
        );
    }
}

#[test]
fn nothing_renders_automatically_during_ingest_or_update() {
    let root = tempfile::tempdir().unwrap();
    init_and_index(root.path());
    // A second index (update) must still not render anything.
    let status = graphity()
        .current_dir(root.path())
        .arg("index")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        !root.path().join(".groundgraph/export").exists(),
        "ingest/update must never create export artifacts"
    );
    // Explicit command only.
    let status = graphity()
        .current_dir(root.path())
        .args(["graph", "--format", "svg"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        root.path().join(".groundgraph/export/graph.svg").is_file(),
        "explicit `graphity graph` writes the export"
    );
}
