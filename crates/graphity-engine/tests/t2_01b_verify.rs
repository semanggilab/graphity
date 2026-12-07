//! T2.01.B independent verification (R13 / V13): adversarial PDF and OOXML
//! fixtures generated here, independent of the implementer's tests. Only public
//! behaviour is asserted. Synthetic data only.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::office_extract::{
    extract, OcrHandle, OcrProvider, OfficeError, OfficeLimits,
};
use groundgraph_engine::structured_extract::Limits;
use groundgraph_store::{SourceBatch, Store};
use serde_json::Value;

const S: &str = "22222222-2222-4222-8222-222222222222";

// ------------------------------------------------------------------ helpers

fn zip_of(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for (name, body) in parts {
        w.start_file(*name, o).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn run_with(
    path: &str,
    bytes: &[u8],
    lim: &Limits,
    off: &OfficeLimits,
    ocr: Option<&dyn OcrProvider>,
) -> Result<SourceBatch, OfficeError> {
    extract(S, path, bytes, lim, off, ocr)
}

fn run(path: &str, bytes: &[u8]) -> Result<SourceBatch, OfficeError> {
    run_with(
        path,
        bytes,
        &Limits::default(),
        &OfficeLimits::default(),
        None,
    )
}

fn meta_of(n: &groundgraph_core::Node) -> Value {
    serde_json::from_str(n.metadata_json.as_deref().unwrap()).unwrap()
}

fn file_meta(b: &SourceBatch) -> Value {
    meta_of(&b.nodes[0])
}

/// (stable_key, name, metadata, fulltext tokens) for every non-file node.
fn sections(b: &SourceBatch) -> Vec<(String, String, Value, String)> {
    let ft: BTreeMap<String, String> = b
        .fulltext
        .iter()
        .map(|r| (r.node_id.clone(), r.body.clone()))
        .collect();
    b.nodes
        .iter()
        .skip(1)
        .map(|n| {
            (
                n.stable_key.clone().unwrap_or_default(),
                n.name.clone().unwrap_or_default(),
                meta_of(n),
                ft.get(&n.id.to_string()).cloned().unwrap_or_default(),
            )
        })
        .collect()
}

fn all_text(b: &SourceBatch) -> String {
    let mut s = String::new();
    for (k, n, m, t) in sections(b) {
        s.push_str(&format!("{k} {n} {m} {t}\n"));
    }
    s.to_lowercase()
}

fn pdf_fixture(pages: &[Option<&str>]) -> Vec<u8> {
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let resources = doc.add_object(dictionary! {"Font" => dictionary!{"F1" => font}});
    let mut kids = Vec::new();
    for text in pages {
        let ops = match text {
            Some(t) => vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![72.into(), 700.into()]),
                Operation::new("Tj", vec![Object::string_literal(*t)]),
                Operation::new("ET", vec![]),
            ],
            None => vec![],
        };
        let content = Content { operations: ops };
        let cid = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let pid = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => cid,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources,
        });
        kids.push(Object::Reference(pid));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids.clone(), "Count" => kids.len() as i64,
        }),
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

struct CountingOcr {
    name: &'static str,
    calls: Arc<AtomicUsize>,
    pages: std::sync::Mutex<Vec<u32>>,
    fail_page: Option<u32>,
}
impl CountingOcr {
    fn new(name: &'static str) -> Arc<Self> {
        Arc::new(Self {
            name,
            calls: Arc::new(AtomicUsize::new(0)),
            pages: Default::default(),
            fail_page: None,
        })
    }
}
impl OcrProvider for CountingOcr {
    fn name(&self) -> &str {
        self.name
    }
    fn recognize_page(&self, _: &[u8], page: u32) -> Result<String, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.pages.lock().unwrap().push(page);
        if self.fail_page == Some(page) {
            return Err("engine crashed".into());
        }
        Ok(format!("ocrword{page}"))
    }
}

// ---------------------------------------------------------- zip / limit abuse

const DOC_OPEN: &str = r#"<w:document xmlns:w="w"><w:body>"#;
const DOC_CLOSE: &str = "</w:body></w:document>";

fn tiny_docx(inner: &str) -> Vec<u8> {
    zip_of(&[(
        "word/document.xml",
        &format!("{DOC_OPEN}{inner}{DOC_CLOSE}"),
    )])
}

#[test]
fn zip_bomb_declared_huge_part_is_rejected_without_expansion() {
    // ~33 MiB of whitespace compresses to a few dozen KiB.
    let pad = " ".repeat(33 * 1024 * 1024);
    let bytes = tiny_docx(&format!("<w:p><w:r><w:t>x</w:t></w:r></w:p>{pad}"));
    assert!(bytes.len() < 200_000, "fixture must be a real bomb");
    let e = run("bomb.docx", &bytes).unwrap_err();
    assert!(matches!(e, OfficeError::LimitExceeded { .. }), "{e:?}");
}

#[test]
fn zip_bomb_small_part_limit_total_limit_and_entry_count_are_enforced() {
    let pad = " ".repeat(100_000);
    let bytes = tiny_docx(&format!("<w:p><w:r><w:t>x</w:t></w:r></w:p>{pad}"));
    let lim = OfficeLimits {
        max_part_bytes: 1000,
        ..OfficeLimits::default()
    };
    let e = run_with("a.docx", &bytes, &Limits::default(), &lim, None).unwrap_err();
    assert!(matches!(e, OfficeError::LimitExceeded { .. }), "{e:?}");

    // cumulative: three slides each under the part limit but over the total
    let slide = |t: &str| {
        format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:sp><p:txBody><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:txBody></p:sp>{}</p:sld>"#,
            " ".repeat(4000)
        )
    };
    let (s1, s2, s3) = (slide("a"), slide("b"), slide("c"));
    let bytes = zip_of(&[
        ("ppt/slides/slide1.xml", &s1),
        ("ppt/slides/slide2.xml", &s2),
        ("ppt/slides/slide3.xml", &s3),
    ]);
    let lim = OfficeLimits {
        max_total_bytes: 9000,
        ..OfficeLimits::default()
    };
    let e = run_with("t.pptx", &bytes, &Limits::default(), &lim, None).unwrap_err();
    assert!(matches!(e, OfficeError::LimitExceeded { .. }), "{e:?}");

    // entry count
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    w.start_file("word/document.xml", o).unwrap();
    w.write_all(format!("{DOC_OPEN}{DOC_CLOSE}").as_bytes())
        .unwrap();
    for i in 0..5000 {
        w.start_file(format!("junk/{i}.txt"), o).unwrap();
    }
    let many = w.finish().unwrap().into_inner();
    let e = run("many.docx", &many).unwrap_err();
    assert!(matches!(e, OfficeError::LimitExceeded { .. }), "{e:?}");
}

#[test]
fn lying_zip_header_sizes_do_not_panic_or_overread() {
    let pad = " ".repeat(200_000);
    let mut bytes = tiny_docx(&format!("<w:p><w:r><w:t>x</w:t></w:r></w:p>{pad}"));
    // patch uncompressed size (central dir offset 24, local header offset 22) to 10
    let mut patched = 0;
    for i in 0..bytes.len().saturating_sub(30) {
        if bytes[i..i + 4] == *b"PK\x01\x02" {
            bytes[i + 24..i + 28].copy_from_slice(&10u32.to_le_bytes());
            patched += 1;
        } else if bytes[i..i + 4] == *b"PK\x03\x04" {
            bytes[i + 22..i + 26].copy_from_slice(&10u32.to_le_bytes());
            patched += 1;
        }
    }
    assert!(patched >= 2);
    // Must not panic; must not silently succeed with truncated "complete" text.
    if let Ok(b) = run("lie.docx", &bytes) {
        // if it somehow parses, the result must still be bounded
        assert!(b.nodes.len() < 100);
    }
}

#[test]
fn path_traversal_entry_names_are_never_written_or_followed() {
    let dir = tempfile::tempdir().unwrap();
    let evil_target = dir.path().join("evil.txt");
    let bytes = zip_of(&[
        (
            "word/document.xml",
            &format!("{DOC_OPEN}<w:p><w:r><w:t>hello</w:t></w:r></w:p>{DOC_CLOSE}"),
        ),
        ("../../evil.txt", "owned"),
        ("/etc/evil2", "owned"),
        ("..\\..\\evil3", "owned"),
    ]);
    let r = run("t.docx", &bytes);
    assert!(r.is_ok(), "{r:?}");
    assert!(!evil_target.exists());
    // PPTX relationship pointing out of the package resolves inside it and
    // fails closed (missing part), never reads outside the zip.
    let pres = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#;
    let rels = r#"<Relationships><Relationship Id="rId1" Type="x/slide" Target="../../../../etc/passwd"/></Relationships>"#;
    let b = zip_of(&[
        ("ppt/presentation.xml", pres),
        ("ppt/_rels/presentation.xml.rels", rels),
    ]);
    assert!(run("t.pptx", &b).is_err());
}

// ------------------------------------------------------------- XML hazards

#[test]
fn malformed_xml_fails_closed_without_panic() {
    for body in [
        "<w:document xmlns:w=\"w\"><w:body><w:p></w:q></w:body></w:document>",
        "<<<<>>>>",
        "",
        "\u{0}\u{1}\u{2}",
        "<w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>unterminated",
    ] {
        let bytes = zip_of(&[("word/document.xml", body)]);
        let _ = run("m.docx", &bytes); // must not panic
    }
    let bad = zip_of(&[("word/document.xml", "<a></b>")]);
    assert!(matches!(
        run("m.docx", &bad),
        Err(OfficeError::Malformed { .. })
    ));
    // invalid UTF-8 inside a part
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    w.write_all(b"<w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>\xff\xfe\x80</w:t></w:r></w:p></w:body></w:document>")
        .unwrap();
    let _ = run("u.docx", &w.finish().unwrap().into_inner());
    // not a zip / empty / wrong container type
    assert!(run("x.docx", b"not a zip").is_err());
    assert!(run("x.xlsx", b"").is_err());
    assert!(run("x.docx", &pdf_fixture(&[Some("a")])).is_err());
    let pptx_as_docx = zip_of(&[("ppt/slides/slide1.xml", "<p:sld/>")]);
    assert!(run("x.docx", &pptx_as_docx).is_err());
    assert!(matches!(
        run("x.doc", b"x"),
        Err(OfficeError::Unsupported(_))
    ));
}

#[test]
fn xxe_and_entity_bombs_are_never_expanded() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, "SECRETMARKER9137").unwrap();
    let mut laughs = String::from("<!ENTITY lol0 \"lol\">");
    for i in 1..10 {
        let prev = format!("&lol{};", i - 1).repeat(10);
        laughs.push_str(&format!("<!ENTITY lol{i} \"{prev}\">"));
    }
    let xml = format!(
        r#"<?xml version="1.0"?><!DOCTYPE d [<!ENTITY xxe SYSTEM "file://{}">{laughs}]>{DOC_OPEN}<w:p><w:r><w:t>before &xxe; mid &lol9; after</w:t></w:r></w:p>{DOC_CLOSE}"#,
        secret.display()
    );
    let bytes = zip_of(&[("word/document.xml", &xml)]);
    let t0 = std::time::Instant::now();
    let r = run("x.docx", &bytes);
    assert!(t0.elapsed().as_secs() < 5, "entity expansion suspected");
    if let Ok(b) = r {
        let text = all_text(&b);
        assert!(
            !text.contains("secretmarker9137"),
            "XXE leaked file content"
        );
        assert!(!text.contains("lollollol"), "internal entity expanded");
        assert!(text.contains("before"), "{text}");
    }
}

// ------------------------------------------------------------------ PDF

#[test]
fn garbled_truncated_and_encrypted_pdfs_fail_closed() {
    let good = pdf_fixture(&[Some("alpha"), Some("beta")]);
    assert!(run("g.pdf", &good).is_ok());
    for cut in [5, 8, 20, good.len() / 3, good.len() / 2, good.len() - 5] {
        let r = std::panic::catch_unwind(|| run("t.pdf", &good[..cut]));
        assert!(r.is_ok(), "panic on truncation at {cut}");
    }
    assert!(run("g.pdf", b"%PDF-1.4\n\x00\x01garbage garbage\n%%EOF").is_err());
    assert!(run("g.pdf", b"hello").is_err());
    // encrypted: add /Encrypt to the trailer
    use lopdf::{dictionary, Document, Object};
    let mut doc = Document::load_mem(&good).unwrap();
    let enc = doc.add_object(dictionary! {
        "Filter" => "Standard", "V" => 1, "R" => 2,
        "O" => Object::string_literal("0123456789012345678901234567890!"),
        "U" => Object::string_literal("0123456789012345678901234567890!"),
        "P" => -4,
    });
    doc.trailer.set("Encrypt", enc);
    doc.trailer.set(
        "ID",
        vec![
            Object::string_literal("0123456789abcdef"),
            Object::string_literal("0123456789abcdef"),
        ],
    );
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    let r = std::panic::catch_unwind(|| run("enc.pdf", &out));
    let r = r.expect("panic on encrypted pdf");
    assert!(
        r.is_err(),
        "encrypted PDF must fail closed, got {:?}",
        r.map(|b| all_text(&b))
    );
}

#[test]
fn pdf_page_anchors_match_page_text_and_coverage_is_honest() {
    let bytes = pdf_fixture(&[
        Some("alphaone"),
        None,
        Some("gammathree"),
        None,
        Some("epsilonfive"),
    ]);
    let b = run("p.pdf", &bytes).unwrap();
    let secs = sections(&b);
    assert_eq!(secs.len(), 3, "only pages with text become nodes");
    for (key, name, meta, ft) in &secs {
        let page = meta["anchor"]["page"].as_u64().unwrap();
        assert_eq!(key, &format!("page-{page}"));
        assert_eq!(name, &format!("Page {page}"));
        assert_eq!(meta["provenance"], "text-layer");
        let want = match page {
            1 => "alphaone",
            3 => "gammathree",
            5 => "epsilonfive",
            p => panic!("unexpected page {p}"),
        };
        assert!(ft.contains(want), "page {page} body {ft}");
    }
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_total"], 5);
    assert_eq!(cov["pages_needing_ocr"], serde_json::json!([2, 4]));
    assert_eq!(cov["partial"], true);
    assert_eq!(cov["ocr"], "off");
}

#[test]
fn pdf_ocr_is_called_only_for_textless_pages_and_labelled() {
    let bytes = pdf_fixture(&[Some("alphaone"), None, Some("gammathree"), None]);
    let mut ocr = CountingOcr::new("fake-ocr");
    Arc::get_mut(&mut ocr).unwrap().fail_page = Some(4);
    let b = run_with(
        "p.pdf",
        &bytes,
        &Limits::default(),
        &OfficeLimits::default(),
        Some(ocr.as_ref()),
    )
    .unwrap();
    assert_eq!(
        *ocr.pages.lock().unwrap(),
        vec![2, 4],
        "OCR only on blank pages"
    );
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_ocr"], serde_json::json!([2]));
    assert_eq!(cov["pages_failed"], serde_json::json!([4]));
    assert_eq!(cov["partial"], true, "a failed OCR page means partial");
    for (_k, _n, m, _t) in sections(&b) {
        let p = m["anchor"]["page"].as_u64().unwrap();
        if p == 2 {
            assert_eq!(m["provenance"], "ocr");
            assert_eq!(m["ocr_engine"], "fake-ocr");
        } else {
            assert_eq!(m["provenance"], "text-layer");
        }
    }
}

#[test]
fn pdf_page_limit_marks_the_rest_uncovered() {
    let bytes = pdf_fixture(&[Some("a1"), Some("b2"), Some("c3"), Some("d4"), Some("e5")]);
    let lim = OfficeLimits {
        max_pages: 2,
        ..OfficeLimits::default()
    };
    let b = run_with("p.pdf", &bytes, &Limits::default(), &lim, None).unwrap();
    assert_eq!(sections(&b).len(), 2);
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_beyond_limit"], 3);
    assert_eq!(cov["partial"], true);
}

// ------------------------------------------------------------------ DOCX

fn para(style: Option<&str>, t: &str) -> String {
    let ppr = style.map_or(String::new(), |s| {
        format!(r#"<w:pPr><w:pStyle w:val="{s}"/></w:pPr>"#)
    });
    format!("<w:p>{ppr}<w:r><w:t>{t}</w:t></w:r></w:p>")
}

#[test]
fn docx_sections_tables_and_paragraph_anchors() {
    let body = [
        para(None, "preamblewordx"),
        para(Some("Heading1"), "Alpha"),
        para(None, "alphabody"),
        para(Some("Heading2"), "Beta"),
        "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>c11</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>c12</w:t></w:r></w:p><w:p><w:r><w:t>c12b</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>c21</w:t></w:r></w:p></w:tc><w:tc/></w:tr></w:tbl>".to_string(),
        para(None, "betabody"),
        // a deleted tracked-change run must not appear
        "<w:p><w:del><w:r><w:delText>deletedsecret</w:delText></w:r></w:del><w:r><w:t>keptword</w:t></w:r></w:p>".to_string(),
        para(Some("Heading1"), "Alpha"),
        para(None, "secondalpha"),
        para(Some("Heading1"), "   "),
        para(None, "afterblank"),
    ]
    .concat();
    let b = run("d.docx", &tiny_docx(&body)).unwrap();
    let secs = sections(&b);
    let keys: Vec<&str> = secs.iter().map(|s| s.0.as_str()).collect();
    let uniq: std::collections::BTreeSet<_> = keys.iter().collect();
    assert_eq!(uniq.len(), keys.len(), "anchors must be unique: {keys:?}");
    // repeated heading "Alpha" must produce two distinct sections
    assert_eq!(secs.iter().filter(|s| s.1 == "Alpha").count(), 2);
    let txt = all_text(&b);
    assert!(!txt.contains("deletedsecret"), "deleted text leaked");
    assert!(txt.contains("keptword"));
    // body words land in the right section
    let find = |title: &str, nth: usize| {
        secs.iter()
            .filter(|s| s.1 == title)
            .nth(nth)
            .unwrap()
            .clone()
    };
    assert!(find("Alpha", 0).3.contains("alphabody"));
    assert!(!find("Alpha", 0).3.contains("secondalpha"));
    assert!(find("Alpha", 1).3.contains("secondalpha"));
    assert!(find("Beta", 0).3.contains("betabody"));
    // table: 2 rows x 2 cols, belongs under Beta
    let table = secs
        .iter()
        .find(|s| s.2["anchor"]["kind"] == "table")
        .expect("table node");
    assert_eq!(table.2["anchor"]["rows"], 2);
    assert_eq!(table.2["anchor"]["cols"], 2);
    assert!(table.0.starts_with(&find("Beta", 0).0), "{}", table.0);
    assert!(table.3.contains("c12") && table.3.contains("c12b") && table.3.contains("c21"));
    // paragraph anchors: Alpha(0) covers paragraphs 2..=3 (heading is #2)
    let a0 = find("Alpha", 0).2["anchor"].clone();
    assert_eq!(a0["kind"], "paragraphs");
    assert!(a0["start"].as_u64().unwrap() <= a0["end"].as_u64().unwrap());
    // preamble content is not attributed to a heading
    assert!(secs
        .iter()
        .any(|s| s.1 == "Preamble" && s.3.contains("preamblewordx")));
}

#[test]
fn docx_node_limit_truncation_is_reported_in_coverage() {
    let mut body = String::new();
    for i in 0..50 {
        body.push_str(&para(Some("Heading1"), &format!("H{i}")));
        body.push_str(&para(None, "x"));
    }
    let lim = Limits {
        max_nodes: 10,
        ..Limits::default()
    };
    let b = run_with(
        "d.docx",
        &tiny_docx(&body),
        &lim,
        &OfficeLimits::default(),
        None,
    )
    .unwrap();
    let m = file_meta(&b);
    assert_eq!(m["truncated"], true);
    assert_eq!(
        m["coverage"]["partial"], true,
        "coverage.partial is false although the node limit truncated the document: {m}"
    );
}

#[test]
fn office_extraction_is_deterministic_and_size_limited() {
    let body = [para(Some("Heading1"), "A"), para(None, "b")].concat();
    let bytes = tiny_docx(&body);
    let (a, b) = (
        run("d.docx", &bytes).unwrap(),
        run("d.docx", &bytes).unwrap(),
    );
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
    let lim = OfficeLimits {
        max_bytes: 100,
        ..OfficeLimits::default()
    };
    assert!(matches!(
        run_with("d.docx", &bytes, &Limits::default(), &lim, None),
        Err(OfficeError::TooLarge { .. })
    ));
}

// ------------------------------------------------------------------ PPTX

fn slide(title: &str, body: &str) -> String {
    format!(
        r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:nvPr/></p:nvSpPr><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
    )
}

fn notes(text: &str) -> String {
    format!(
        r#"<p:notes xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#
    )
}

#[test]
fn pptx_slide_order_follows_presentation_xml_not_file_names() {
    let pres = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="1" r:id="rId9"/><p:sldId id="2" r:id="rId3"/><p:sldId id="3" r:id="rId5"/></p:sldIdLst></p:presentation>"#;
    let rels = r#"<Relationships>
<Relationship Id="rId3" Type="http://x/slide" Target="slides/slide1.xml"/>
<Relationship Id="rId5" Type="http://x/slide" Target="slides/slide10.xml"/>
<Relationship Id="rId9" Type="http://x/slide" Target="slides/slide2.xml"/></Relationships>"#;
    let s1 = slide("OnFile1", "bodyone");
    let s2 = slide("OnFile2", "bodytwo");
    let s10 = slide("OnFile10", "bodyten");
    let n2 = notes("notesfortwo");
    let s2rels = r#"<Relationships><Relationship Id="rId1" Type="http://x/notesSlide" Target="../notesSlides/notesSlide7.xml"/><Relationship Id="rId2" Type="http://x/hyperlink" Target="http://evil.example/" TargetMode="External"/></Relationships>"#;
    let bytes = zip_of(&[
        ("ppt/presentation.xml", pres),
        ("ppt/_rels/presentation.xml.rels", rels),
        ("ppt/slides/slide1.xml", &s1),
        ("ppt/slides/slide2.xml", &s2),
        ("ppt/slides/slide10.xml", &s10),
        ("ppt/slides/_rels/slide2.xml.rels", s2rels),
        ("ppt/notesSlides/notesSlide7.xml", &n2),
    ]);
    let b = run("deck.pptx", &bytes).unwrap();
    let secs = sections(&b);
    let slides: Vec<_> = secs
        .iter()
        .filter(|s| s.2["anchor"]["kind"] == "slide")
        .collect();
    assert_eq!(slides.len(), 3);
    // presentation order: slide2.xml, slide1.xml, slide10.xml
    let order: Vec<(u64, &str)> = slides
        .iter()
        .map(|s| {
            (
                s.2["anchor"]["slide"].as_u64().unwrap(),
                s.2["anchor"]["part"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            (1, "ppt/slides/slide2.xml"),
            (2, "ppt/slides/slide1.xml"),
            (3, "ppt/slides/slide10.xml")
        ]
    );
    assert!(
        slides[0].1.starts_with("Slide 1: OnFile2"),
        "{}",
        slides[0].1
    );
    assert!(slides[0].3.contains("bodytwo"));
    // notes attach to presentation-slide 1 only
    let n = secs
        .iter()
        .find(|s| s.2["anchor"]["kind"] == "notes")
        .expect("notes");
    assert_eq!(n.2["anchor"]["slide"], 1);
    assert!(n.3.contains("notesfortwo"));
    assert_eq!(
        secs.iter()
            .filter(|s| s.2["anchor"]["kind"] == "notes")
            .count(),
        1
    );
}

#[test]
fn pptx_without_presentation_xml_sorts_numerically_and_missing_part_fails() {
    let (s2, s10) = (slide("Two", "x"), slide("Ten", "y"));
    let bytes = zip_of(&[
        ("ppt/slides/slide10.xml", &s10),
        ("ppt/slides/slide2.xml", &s2),
    ]);
    let b = run("d.pptx", &bytes).unwrap();
    let slides: Vec<_> = sections(&b)
        .into_iter()
        .filter(|s| s.2["anchor"]["kind"] == "slide")
        .collect();
    assert!(
        slides[0].1.contains("Two") && slides[1].1.contains("Ten"),
        "{:?}",
        slides.iter().map(|s| &s.1).collect::<Vec<_>>()
    );
    // a slide listed in presentation.xml but absent from the zip -> fail closed
    let pres = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="1" r:id="rId1"/><p:sldId id="2" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
    let rels = r#"<Relationships><Relationship Id="rId1" Type="x/slide" Target="slides/slide1.xml"/><Relationship Id="rId2" Type="x/slide" Target="slides/slide2.xml"/></Relationships>"#;
    let s1 = slide("One", "z");
    let bytes = zip_of(&[
        ("ppt/presentation.xml", pres),
        ("ppt/_rels/presentation.xml.rels", rels),
        ("ppt/slides/slide1.xml", &s1),
    ]);
    assert!(run("d.pptx", &bytes).is_err());
    assert!(run("e.pptx", &zip_of(&[("ppt/other.xml", "<a/>")])).is_err());
}

// ------------------------------------------------------------------ XLSX

fn xlsx(sheets: &[(&str, &str, &str)], shared: &str) -> Vec<u8> {
    // (name, state, sheet xml body)
    let mut wb = String::from(r#"<workbook xmlns="m" xmlns:r="r"><sheets>"#);
    let mut rels = String::from("<Relationships>");
    let mut parts: Vec<(String, String)> = Vec::new();
    for (i, (name, state, body)) in sheets.iter().enumerate() {
        let n = i + 1;
        let st = if state.is_empty() {
            String::new()
        } else {
            format!(r#" state="{state}""#)
        };
        wb.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{n}"{st} r:id="rId{n}"/>"#
        ));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{n}" Type="x/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        ));
        parts.push((
            format!("xl/worksheets/sheet{n}.xml"),
            format!(r#"<worksheet xmlns="m"><sheetData>{body}</sheetData></worksheet>"#),
        ));
    }
    wb.push_str("</sheets></workbook>");
    rels.push_str("</Relationships>");
    let ss = format!(r#"<sst xmlns="m">{shared}</sst>"#);
    let mut all: Vec<(&str, &str)> = vec![
        ("xl/workbook.xml", &wb),
        ("xl/_rels/workbook.xml.rels", &rels),
        ("xl/sharedStrings.xml", &ss),
    ];
    for (n, b) in &parts {
        all.push((n, b));
    }
    zip_of(&all)
}

#[test]
fn xlsx_multi_sheet_ranges_sparse_merged_hidden_and_chunks() {
    let shared = "<si><t>hdrname</t></si><si><t>second</t></si><si><r><t>rich</t></r><r><t>text</t></r><rPh><t>PHONETICJUNK</t></rPh></si>";
    let s1 = r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row>
<row r="3"><c r="B3"><v>42</v></c><c r="AA3" t="inlineStr"><is><t>inlinevalue</t></is></c></row>
<row r="4"><c r="A4" t="b"><v>1</v></c><c r="B4"><f>SUM(B3)</f><v>99</v></c><c r="C4"><f>NOCACHE()</f></c><c r="D4" t="s"><v>2</v></c><c r="E4" t="s"><v>777</v></c></row>
<mergeCells count="1"><mergeCell ref="A1:C2"/></mergeCells>"#;
    let s2 = r#"<row r="1"><c r="A1"><v>sheet2val</v></c></row>"#;
    let s3 = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>hiddenval</t></is></c></row>"#;
    let s4 = r#""#; // empty sheet
    let bytes = xlsx(
        &[
            ("Data One", "", s1),
            ("Data-One", "", s2),
            ("Hid", "hidden", s3),
            ("Empty", "", s4),
        ],
        shared,
    );
    let b = run("w.xlsx", &bytes).unwrap();
    let secs = sections(&b);
    let keys: Vec<&str> = secs.iter().map(|s| s.0.as_str()).collect();
    let uniq: std::collections::BTreeSet<_> = keys.iter().collect();
    assert_eq!(uniq.len(), keys.len(), "duplicate anchors {keys:?}");
    let sheet1 = secs
        .iter()
        .find(|s| s.2["anchor"]["kind"] == "sheet" && s.2["anchor"]["sheet"] == "Data One")
        .unwrap();
    // rows 1,3,4 present; max col AA (27)
    assert_eq!(sheet1.2["anchor"]["range"], "A1:AA4", "{}", sheet1.2);
    assert_eq!(sheet1.2["has_formulas"], true);
    let txt = all_text(&b);
    assert!(txt.contains("inlinevalue") && txt.contains("hdrname") && txt.contains("second"));
    assert!(
        txt.contains("rich text") || txt.contains("richtext"),
        "{txt}"
    );
    assert!(!txt.contains("phoneticjunk"), "phonetic run leaked");
    assert!(txt.contains("99"), "cached formula value kept");
    assert!(txt.contains("true"));
    // hidden sheet is still extracted but flagged; coverage counts it
    let hid = secs
        .iter()
        .find(|s| s.2["anchor"]["sheet"] == "Hid" && s.2["anchor"]["kind"] == "sheet")
        .unwrap();
    assert_eq!(hid.2["hidden"], true);
    assert_eq!(file_meta(&b)["coverage"]["hidden_sheets"], 1);
    // cell ranges of row chunks reference the right rows
    let chunk = secs
        .iter()
        .find(|s| s.2["anchor"]["kind"] == "cell_range" && s.2["anchor"]["sheet"] == "Data One")
        .unwrap();
    assert_eq!(chunk.2["anchor"]["first_row"], 1);
    assert_eq!(chunk.2["anchor"]["last_row"], 4);
    // sheet2 content only under sheet2
    let two = secs.iter().find(|s| s.3.contains("sheet2val")).unwrap();
    assert_eq!(two.2["anchor"]["sheet"], "Data-One");
}

#[test]
fn xlsx_row_chunking_and_cell_limit() {
    let mut rows = String::new();
    for r in 1..=7 {
        rows.push_str(&format!(
            r#"<row r="{r}"><c r="A{r}"><v>v{r}</v></c><c r="B{r}"><v>w{r}</v></c></row>"#
        ));
    }
    let bytes = xlsx(&[("S", "", &rows)], "");
    let lim = OfficeLimits {
        rows_per_chunk: 3,
        ..OfficeLimits::default()
    };
    let b = run_with("c.xlsx", &bytes, &Limits::default(), &lim, None).unwrap();
    let ranges: Vec<(u64, u64)> = sections(&b)
        .iter()
        .filter(|s| s.2["anchor"]["kind"] == "cell_range")
        .map(|s| {
            (
                s.2["anchor"]["first_row"].as_u64().unwrap(),
                s.2["anchor"]["last_row"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(ranges, [(1, 3), (4, 6), (7, 7)]);
    // cell cap -> truncated + partial
    let lim = OfficeLimits {
        max_cells: 5,
        ..OfficeLimits::default()
    };
    let b = run_with("c.xlsx", &bytes, &Limits::default(), &lim, None).unwrap();
    let m = file_meta(&b);
    assert_eq!(m["coverage"]["cells"], 5);
    assert_eq!(m["coverage"]["partial"], true);
    assert!(!all_text(&b).contains("w7"));
}

#[test]
fn xlsx_cells_without_r_attribute_are_not_silently_dropped() {
    // `r` is optional in SpreadsheetML (cells then follow sequentially).
    let rows = r#"<row><c t="inlineStr"><is><t>noreferenceword</t></is></c></row>"#;
    let b = run("n.xlsx", &xlsx(&[("S", "", rows)], "")).unwrap();
    let m = file_meta(&b);
    assert!(
        all_text(&b).contains("noreferenceword") || m["coverage"]["partial"] == true,
        "a cell without r= vanished with coverage.partial=false: {m}"
    );
}

// ------------------------------------------------------- ingest / fingerprint

fn store(dir: &std::path::Path) -> Store {
    let mut s = Store::open(dir.join("g.sqlite")).unwrap();
    s.migrate().unwrap();
    s
}

#[test]
fn ingest_no_change_makes_zero_ocr_calls_and_option_changes_reextract() {
    let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(
        r.path().join("scan.pdf"),
        pdf_fixture(&[Some("hello"), None]),
    )
    .unwrap();
    std::fs::write(r.path().join("a.docx"), tiny_docx(&para(None, "docword"))).unwrap();
    let mut s = store(d.path());
    let ocr = CountingOcr::new("ocr-a");
    let opts = |o: Arc<CountingOcr>| IngestOptions {
        ocr: OcrHandle(Some(o)),
        ..IngestOptions::default()
    };
    let one = ingest_structural(&mut s, S, r.path(), &opts(ocr.clone())).unwrap();
    assert_eq!(one.index.extracted.len(), 2, "{one:?}");
    assert_eq!(ocr.calls.load(Ordering::SeqCst), 1);
    let gen = s.current_generation().unwrap();
    let two = ingest_structural(&mut s, S, r.path(), &opts(ocr.clone())).unwrap();
    assert!(two.index.extracted.is_empty());
    assert_eq!(
        ocr.calls.load(Ordering::SeqCst),
        1,
        "no-change run called OCR"
    );
    assert_eq!(s.current_generation().unwrap(), gen);
    // changing the OCR engine identity re-extracts (and re-calls OCR)
    let ocr_b = CountingOcr::new("ocr-b");
    let three = ingest_structural(&mut s, S, r.path(), &opts(ocr_b.clone())).unwrap();
    assert!(!three.index.extracted.is_empty());
    assert_eq!(ocr_b.calls.load(Ordering::SeqCst), 1);
    // changing office limits re-extracts too
    let mut o = opts(ocr_b.clone());
    o.office.max_pages = 7;
    let four = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert!(
        !four.index.extracted.is_empty(),
        "limit change must invalidate"
    );
}

#[test]
fn ingest_corrupt_and_symlinked_office_files_are_isolated() {
    let (d, r, out) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    std::fs::write(r.path().join("bad.docx"), b"PK\x03\x04garbage").unwrap();
    std::fs::write(r.path().join("ok.docx"), tiny_docx(&para(None, "okword"))).unwrap();
    std::fs::write(
        out.path().join("outside.docx"),
        tiny_docx(&para(None, "outsideword")),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(out.path().join("outside.docx"), r.path().join("link.docx"))
        .unwrap();
    let mut s = store(d.path());
    let rep = ingest_structural(&mut s, S, r.path(), &IngestOptions::default()).unwrap();
    assert!(
        rep.index.failed.iter().any(|(p, _)| p == "bad.docx"),
        "{rep:?}"
    );
    assert!(rep.index.extracted.contains(&"ok.docx".to_string()));
    assert!(
        !rep.index.extracted.contains(&"link.docx".to_string()),
        "symlink followed"
    );
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH 'outsideword'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}
