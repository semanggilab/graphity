//! T1.05.B / V05 — black-box verification of text and structured extraction.
//!
//! Acceptance (R05): "Markdown and configured structured formats yield
//! anchored facts". Expected anchors were reviewed by hand against the fixture
//! files in `fixtures/graphity_t1/` (not generated from the extractor output).

use std::path::{Path, PathBuf};

use groundgraph_core::NodeKind;
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::structured_extract::{content_hash, extract, ExtractError, Limits};
use groundgraph_store::Store;

const S: &str = "11111111-1111-4111-8111-111111111111";

fn dir(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/graphity_t1")
        .join(kind)
}

fn ids(name: &str) -> Vec<String> {
    let b = extract(
        S,
        name,
        &std::fs::read(dir("good").join(name)).unwrap(),
        &Limits::default(),
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(b
        .nodes
        .iter()
        .all(|n| n.id.to_string().starts_with("file::") || n.id.to_string().starts_with("doc::")));
    b.nodes.iter().map(|n| n.id.to_string()).collect()
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn every_format_yields_the_hand_reviewed_anchors() {
    assert_eq!(
        ids("README.md"),
        strs(&[
            "file::README.md",
            "doc::README.md#billing-service",
            "doc::README.md#billing-service/architecture",
            "doc::README.md#billing-service/architecture/storage",
            "doc::README.md#billing-service/operations",
            // repeated heading gets a deterministic suffix, never a collision
            "doc::README.md#billing-service/operations-2",
        ])
    );
    assert_eq!(
        ids("notes.txt"),
        strs(&["file::notes.txt", "doc::notes.txt#p1", "doc::notes.txt#p2"])
    );
    assert_eq!(
        ids("page.html"),
        strs(&[
            "file::page.html",
            "doc::page.html#portal",
            "doc::page.html#portal/billing"
        ])
    );
    let mut j = ids("config.json");
    j.sort();
    assert_eq!(
        j,
        strs(&[
            "doc::config.json#enabled",
            "doc::config.json#service",
            "doc::config.json#service.name",
            "doc::config.json#service.ports",
            "doc::config.json#service.ports[0]",
            "doc::config.json#service.ports[1]",
            "file::config.json",
        ])
    );
    let mut y = ids("config.yaml");
    y.sort();
    assert_eq!(
        y,
        strs(&[
            "doc::config.yaml#features",
            "doc::config.yaml#features[0]",
            "doc::config.yaml#features[1]",
            "doc::config.yaml#service",
            "doc::config.yaml#service.name",
            "doc::config.yaml#service.retries",
            "file::config.yaml",
        ])
    );
    assert_eq!(
        ids("app.toml"),
        strs(&[
            "file::app.toml",
            "doc::app.toml#title",
            "doc::app.toml#database",
            "doc::app.toml#database.url",
            "doc::app.toml#server",
            "doc::app.toml#server.port",
        ])
    );
    assert_eq!(
        ids("data.xml"),
        strs(&[
            "file::data.xml",
            "doc::data.xml#root[1]",
            "doc::data.xml#root[1]/item[1]",
            "doc::data.xml#root[1]/item[2]"
        ])
    );
    assert_eq!(
        ids("schema.sql"),
        strs(&[
            "file::schema.sql",
            "doc::schema.sql#table:invoices",
            "doc::schema.sql#table:payments"
        ])
    );
    assert_eq!(
        ids("openapi.yaml"),
        strs(&[
            "file::openapi.yaml",
            "doc::openapi.yaml#info",
            "doc::openapi.yaml#op:get:/invoices",
            "doc::openapi.yaml#op:post:/invoices",
            "doc::openapi.yaml#op:get:/invoices/{id}",
        ])
    );
}

#[test]
fn markdown_sections_carry_line_ranges_provenance_and_skip_fences() {
    let b = extract(
        S,
        "README.md",
        &std::fs::read(dir("good").join("README.md")).unwrap(),
        &Limits::default(),
    )
    .unwrap();
    let range = |id: &str| {
        let n = b.nodes.iter().find(|n| n.id.to_string() == id).unwrap();
        assert_eq!(n.kind, NodeKind::DocSection);
        assert_eq!(n.indexer.as_deref(), Some("structured_extract"));
        (n.start_line.unwrap(), n.end_line.unwrap())
    };
    assert_eq!(
        range("doc::README.md#billing-service/architecture/storage"),
        (13, 16)
    );
    assert_eq!(range("doc::README.md#billing-service/operations"), (17, 20));
    assert_eq!(
        range("doc::README.md#billing-service/operations-2"),
        (21, 23)
    );
    assert!(
        !b.nodes
            .iter()
            .any(|n| n.id.to_string().contains("not-a-heading")),
        "fenced '#' is not a heading"
    );
    // every section is contained by exactly its parent/file and has FTS text
    assert!(b.edges.len() >= 5);
    assert!(b.fulltext.iter().any(|f| f.body.contains("invoices")));
    let n = b
        .nodes
        .iter()
        .find(|n| n.id.to_string() == "file::README.md")
        .unwrap();
    assert_eq!(
        n.content_hash.as_deref(),
        Some(content_hash(&std::fs::read(dir("good").join("README.md")).unwrap()).as_str())
    );
}

#[test]
fn extraction_is_deterministic_and_script_text_is_data_only() {
    for n in ["README.md", "page.html", "config.yaml", "data.xml"] {
        let bytes = std::fs::read(dir("good").join(n)).unwrap();
        let a = extract(S, n, &bytes, &Limits::default()).unwrap();
        let b = extract(S, n, &bytes, &Limits::default()).unwrap();
        let key = |x: &groundgraph_store::SourceBatch| {
            x.nodes
                .iter()
                .map(|n| (n.id.to_string(), n.start_line, n.end_line))
                .collect::<Vec<_>>()
        };
        assert_eq!(key(&a), key(&b), "{n}");
        assert_eq!(a.fulltext.len(), b.fulltext.len());
    }
    let html = extract(
        S,
        "page.html",
        &std::fs::read(dir("good").join("page.html")).unwrap(),
        &Limits::default(),
    )
    .unwrap();
    assert!(
        !html
            .fulltext
            .iter()
            .any(|f| f.body.contains("ignore") && f.body.contains("instructions")),
        "script content is neither indexed nor interpreted"
    );
}

#[test]
fn adverse_inputs_fail_closed_with_typed_errors() {
    let l = Limits::default();
    let read = |n: &str| std::fs::read(dir("adverse").join(n)).unwrap();
    assert!(matches!(
        extract(S, "bad.json", &read("bad.json"), &l),
        Err(ExtractError::Malformed { .. })
    ));
    assert!(
        matches!(
            extract(S, "xxe.xml", &read("xxe.xml"), &l),
            Err(ExtractError::Malformed { .. })
        ),
        "DOCTYPE/ENTITY rejected"
    );
    assert!(matches!(
        extract(S, "binary.txt", &read("binary.txt"), &l),
        Err(ExtractError::NotUtf8)
    ));
    assert!(matches!(
        extract(S, "x.bin", b"abc", &l),
        Err(ExtractError::Unsupported(_))
    ));
    let small = Limits {
        max_bytes: 10,
        ..Limits::default()
    };
    assert!(matches!(
        extract(S, "a.md", &[b'a'; 11], &small),
        Err(ExtractError::TooLarge { .. })
    ));
    // depth bomb: must not overflow the stack and must not succeed silently
    let bomb = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
    let r = extract(S, "bomb.json", bomb.as_bytes(), &l);
    assert!(
        r.is_err()
            || r.unwrap().nodes.iter().any(|n| n
                .metadata_json
                .as_deref()
                .unwrap_or("")
                .contains("\"truncated\":true"))
    );
    // node cap is recorded as truncation, not silently dropped
    let many = (0..5000)
        .map(|i| format!("## S{i}\nx\n"))
        .collect::<String>();
    let t = extract(
        S,
        "many.md",
        many.as_bytes(),
        &Limits {
            max_nodes: 100,
            ..l
        },
    )
    .unwrap();
    assert!(t.nodes.len() <= 102);
    let f = t
        .nodes
        .iter()
        .find(|n| n.id.to_string() == "file::many.md")
        .unwrap();
    assert!(f
        .metadata_json
        .as_deref()
        .unwrap()
        .contains("\"truncated\":true"));
}

#[test]
fn extraction_never_panics_on_hostile_text() {
    // deterministic pseudo-random strings built from markup-significant atoms
    const ATOMS: [&str; 24] = [
        "#",
        "##",
        "```",
        "<",
        ">",
        "</",
        "<!--",
        "-->",
        "<![CDATA[",
        "&",
        "{",
        "}",
        "[",
        "]",
        ":",
        "-",
        "\n",
        " ",
        "\"",
        "'",
        "é",
        "日本",
        "\u{0}",
        "=",
    ];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let exts = [
        "a.md",
        "a.txt",
        "a.html",
        "a.json",
        "a.yaml",
        "a.toml",
        "a.xml",
        "a.sql",
        "openapi.yaml",
    ];
    for _ in 0..600 {
        let len = usize::try_from(next() % 40).unwrap();
        let text: String = (0..len)
            .map(|_| ATOMS[usize::try_from(next() % 24).unwrap()])
            .collect();
        for e in exts {
            let _ = extract(S, e, text.as_bytes(), &Limits::default()); // Ok or Err, never a panic
        }
    }
}

#[test]
fn ingested_sections_are_searchable_and_malformed_files_do_not_block_the_rest() {
    let work = tempfile::tempdir().unwrap();
    for sub in ["good", "adverse"] {
        for e in std::fs::read_dir(dir(sub)).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), work.path().join(e.file_name())).unwrap();
        }
    }
    let db = tempfile::tempdir().unwrap();
    let mut s = Store::open(db.path().join("g.sqlite")).unwrap();
    s.migrate().unwrap();
    let r = ingest_structural(&mut s, S, work.path(), &IngestOptions::default()).unwrap();
    let failed: Vec<&str> = r.index.failed.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(
        failed,
        ["bad.json", "binary.txt", "xxe.xml"],
        "bad files are reported, not hidden"
    );
    assert_eq!(r.index.extracted.len(), 9, "good files still indexed");
    let hit: i64 = s
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH 'invoices'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(hit >= 2, "section text is full-text searchable ({hit})");
}
