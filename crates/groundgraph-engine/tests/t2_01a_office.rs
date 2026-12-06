//! T2.01 / R13 / V13: PDF, DOCX, PPTX and XLSX extraction with location-aware
//! anchors, opt-in OCR, fail-closed adverse inputs and parser limits. All
//! fixtures are synthetic and built in memory.

use std::io::Write;

use groundgraph_engine::office_extract::{
    extract, supports, OcrProvider, OfficeError, OfficeLimits,
};
use groundgraph_engine::structured_extract::Limits;
use groundgraph_store::SourceBatch;
use serde_json::Value;

const S: &str = "11111111-1111-4111-8111-111111111111";

fn zip_of(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for (name, body) in parts {
        w.start_file(*name, o).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn run(path: &str, bytes: &[u8]) -> Result<SourceBatch, OfficeError> {
    extract(
        S,
        path,
        bytes,
        &Limits::default(),
        &OfficeLimits::default(),
        None,
    )
}

fn meta(b: &SourceBatch, name_part: &str) -> Value {
    let n = b
        .nodes
        .iter()
        .find(|n| n.name.as_deref().is_some_and(|x| x.contains(name_part)))
        .unwrap_or_else(|| panic!("no node named like {name_part}"));
    serde_json::from_str(n.metadata_json.as_deref().unwrap()).unwrap()
}

fn node<'a>(b: &'a SourceBatch, id_suffix: &str) -> &'a groundgraph_core::Node {
    b.nodes
        .iter()
        .find(|n| n.id.to_string().ends_with(id_suffix))
        .unwrap_or_else(|| panic!("no node {id_suffix}"))
}

fn file_meta(b: &SourceBatch) -> Value {
    serde_json::from_str(b.nodes[0].metadata_json.as_deref().unwrap()).unwrap()
}

// ---------------------------------------------------------------- fixtures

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

fn docx_fixture() -> Vec<u8> {
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>Intro line before any heading.</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Requirements</w:t></w:r></w:p>
<w:p><w:r><w:t>REQ-101 The system shall </w:t></w:r><w:r><w:t>export reports &amp; logs.</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>ID</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Status</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>REQ-101</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Open</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Details</w:t></w:r></w:p>
<w:p><w:r><w:t>Detail paragraph.</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Details</w:t></w:r></w:p>
<w:p><w:r><w:t>A second top-level Details heading.</w:t></w:r></w:p>
</w:body></w:document>"#;
    zip_of(&[
        ("word/document.xml", doc),
        ("[Content_Types].xml", "<Types/>"),
    ])
}

fn pptx_fixture() -> Vec<u8> {
    let pres = r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId1"/></p:sldIdLst></p:presentation>"#;
    // rId2 -> slide2.xml listed FIRST: presentation order must beat file-name order.
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/slide" Target="slides/slide1.xml"/><Relationship Id="rId2" Type="http://x/slide" Target="slides/slide2.xml"/></Relationships>"#;
    let slide = |title: &str, body: &str| {
        format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld></p:sld>"#
        )
    };
    let slide2 = format!(
        "{}{}",
        slide("Roadmap", "Ship REQ-202 in Q3"),
        r#"<a:tbl xmlns:a="a"><a:tr><a:tc><a:txBody><a:p><a:r><a:t>Phase</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>Owner</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl>"#
    );
    let slide1_rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#;
    let notes = r#"<p:notes xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Speaker note about rollout.</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>7</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld></p:notes>"#;
    zip_of(&[
        ("ppt/presentation.xml", pres),
        ("ppt/_rels/presentation.xml.rels", rels),
        ("ppt/slides/slide1.xml", &slide("Overview", "Welcome")),
        ("ppt/slides/_rels/slide1.xml.rels", slide1_rels),
        ("ppt/notesSlides/notesSlide1.xml", notes),
        ("ppt/slides/slide2.xml", &slide2),
    ])
}

fn xlsx_fixture(rows: u32) -> Vec<u8> {
    let wb = r#"<workbook xmlns="m" xmlns:r="r"><sheets><sheet name="Sales Q1" sheetId="1" r:id="rId1"/><sheet name="Hidden" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#;
    let rels = r#"<Relationships xmlns="p"><Relationship Id="rId1" Type="http://x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://x/worksheet" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#;
    let shared = r#"<sst xmlns="m"><si><t>Region</t></si><si><t>Revenue</t></si><si><r><t>North</t></r><rPh><t>IGNORED</t></rPh></si></sst>"#;
    let mut sheet1 = String::from(
        r#"<worksheet xmlns="m"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>"#,
    );
    for r in 2..=rows {
        sheet1.push_str(&format!(
            r#"<row r="{r}"><c r="A{r}" t="s"><v>2</v></c><c r="B{r}"><f>SUM(1,2)</f><v>{}</v></c></row>"#,
            r * 10
        ));
    }
    sheet1.push_str("</sheetData></worksheet>");
    let sheet2 = r#"<worksheet xmlns="m"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>secret-ish</t></is></c></row></sheetData></worksheet>"#;
    zip_of(&[
        ("xl/workbook.xml", wb),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", shared),
        ("xl/worksheets/sheet1.xml", &sheet1),
        ("xl/worksheets/sheet2.xml", sheet2),
    ])
}

// ----------------------------------------------------------------- positive

#[test]
fn supported_extensions_are_by_name_only() {
    for p in ["a.pdf", "b.DOCX", "c/d.pptx", "e.xlsx"] {
        assert!(supports(p), "{p}");
    }
    for p in ["a.doc", "b.xls", "c.md", "pdf", "d.pdf.txt"] {
        assert!(!supports(p), "{p}");
    }
}

#[test]
fn pdf_pages_carry_page_anchors_and_report_table_limits() {
    let b = run(
        "r/spec.pdf",
        &pdf_fixture(&[Some("Alpha page text"), Some("Beta REQ-303 text")]),
    )
    .unwrap();
    let p1 = node(&b, "#page-1");
    let p2 = node(&b, "#page-2");
    assert_eq!(p1.name.as_deref(), Some("Page 1"));
    assert_eq!(p2.name.as_deref(), Some("Page 2"));
    let m = meta(&b, "Page 2");
    assert_eq!(m["anchor"]["kind"], "page");
    assert_eq!(m["anchor"]["page"], 2);
    assert_eq!(m["provenance"], "text-layer");
    assert!(m["mentions"].to_string().contains("REQ-303"), "{m}");
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_total"], 2);
    assert_eq!(cov["pages_with_text"], 2);
    assert_eq!(cov["tables"], "not_detected_for_pdf");
    assert_eq!(cov["partial"], false);
    assert!(b.fulltext.iter().any(|f| f.body.contains("alpha")));
}

#[test]
fn pdf_page_without_text_layer_is_reported_partial_unless_ocr_opted_in() {
    let pdf = pdf_fixture(&[Some("Has text"), None]);
    let b = run("scan.pdf", &pdf).unwrap();
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_needing_ocr"], serde_json::json!([2]));
    assert_eq!(cov["partial"], true);
    assert_eq!(cov["ocr"], "off");
    assert!(b
        .nodes
        .iter()
        .all(|n| !n.id.to_string().ends_with("#page-2")));

    struct Mock;
    impl OcrProvider for Mock {
        fn name(&self) -> &str {
            "mock-ocr"
        }
        fn recognize_page(&self, _pdf: &[u8], page: u32) -> Result<String, String> {
            Ok(format!("recognized page {page}"))
        }
    }
    let b = extract(
        S,
        "scan.pdf",
        &pdf,
        &Limits::default(),
        &OfficeLimits::default(),
        Some(&Mock),
    )
    .unwrap();
    let m = meta(&b, "Page 2");
    assert_eq!(m["provenance"], "ocr");
    assert_eq!(m["ocr_engine"], "mock-ocr");
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_ocr"], serde_json::json!([2]));
    assert_eq!(cov["partial"], false);
    // the text-layer page is unchanged by OCR
    assert_eq!(meta(&b, "Page 1")["provenance"], "text-layer");
}

#[test]
fn docx_headings_nest_tables_anchor_and_repeated_headings_stay_distinct() {
    let b = run("doc/spec.docx", &docx_fixture()).unwrap();
    let ids: Vec<String> = b.nodes.iter().map(|n| n.id.to_string()).collect();
    assert!(ids.iter().any(|i| i.ends_with("#preamble")), "{ids:?}");
    assert!(ids.iter().any(|i| i.ends_with("#requirements")), "{ids:?}");
    assert!(
        ids.iter().any(|i| i.ends_with("#requirements/details")),
        "{ids:?}"
    );
    assert!(ids.iter().any(|i| i.ends_with("#details")), "{ids:?}");
    // section text and entity decoding
    let req = node(&b, "#requirements");
    assert_eq!(req.name.as_deref(), Some("Requirements"));
    let fts: Vec<&str> = b.fulltext.iter().map(|f| f.body.as_str()).collect();
    assert!(fts.iter().any(|f| f.contains("logs")), "{fts:?}");
    // the table is its own anchored node under the heading
    let t = node(&b, "#requirements/table-1");
    assert!(t.name.as_deref().unwrap().contains("table 1, 2x2"));
    let tm: Value = serde_json::from_str(t.metadata_json.as_deref().unwrap()).unwrap();
    assert_eq!(tm["anchor"]["kind"], "table");
    assert_eq!(tm["anchor"]["rows"], 2);
    assert_eq!(tm["anchor"]["cols"], 2);
    assert!(b.fulltext.iter().any(|f| f.body.contains("open")));
    // tables and paragraphs counted in coverage
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["tables"], 1);
    assert_eq!(cov["headers_footers_comments"], "not_extracted");
}

#[test]
fn pptx_slides_follow_presentation_order_with_titles_tables_and_notes() {
    let b = run("deck.pptx", &pptx_fixture()).unwrap();
    // presentation.xml lists slide2.xml first -> it is slide 1
    let s1 = node(&b, "#slide-1");
    assert_eq!(s1.name.as_deref(), Some("Slide 1: Roadmap"));
    let s2 = node(&b, "#slide-2");
    assert_eq!(s2.name.as_deref(), Some("Slide 2: Overview"));
    let m: Value = serde_json::from_str(s1.metadata_json.as_deref().unwrap()).unwrap();
    assert_eq!(m["anchor"]["part"], "ppt/slides/slide2.xml");
    assert!(m["mentions"].to_string().contains("REQ-202"));
    assert!(b
        .nodes
        .iter()
        .any(|n| n.id.to_string().ends_with("#slide-1/table-1")));
    let notes = node(&b, "#slide-2/notes");
    assert!(b
        .fulltext
        .iter()
        .any(|f| f.node_id == notes.id.to_string() && f.body.contains("rollout")));
    // slide-number placeholder text must not leak into notes
    assert!(!b
        .fulltext
        .iter()
        .any(|f| f.node_id == notes.id.to_string() && f.body.contains('7')));
    assert_eq!(
        file_meta(&b)["coverage"]["slide_order_from"],
        "presentation.xml"
    );
}

#[test]
fn xlsx_sheets_have_ranges_chunks_hidden_flag_and_cached_formula_values() {
    let b = run("data/q1.xlsx", &xlsx_fixture(120)).unwrap();
    let sheet = node(&b, "#sheet-sales-q1");
    assert_eq!(sheet.name.as_deref(), Some("Sheet Sales Q1 A1:B120"));
    let m: Value = serde_json::from_str(sheet.metadata_json.as_deref().unwrap()).unwrap();
    assert_eq!(m["anchor"]["range"], "A1:B120");
    assert_eq!(m["has_formulas"], true);
    assert_eq!(m["hidden"], false);
    // 120 rows / 50 per chunk = 3 chunks with exact ranges
    for (a, z) in [(1, 50), (51, 100), (101, 120)] {
        let c = node(&b, &format!("#sheet-sales-q1/rows-{a}-{z}"));
        assert_eq!(
            c.name.as_deref(),
            Some(format!("Sales Q1!A{a}:B{z}").as_str())
        );
    }
    // shared string resolved, phonetic run ignored, cached value (not formula) kept
    let all = b
        .fulltext
        .iter()
        .map(|f| f.body.clone())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(all.contains("north"));
    assert!(!all.contains("ignored"));
    assert!(all.contains("1200"));
    assert!(!all.contains("sum"));
    // hidden sheet is still indexed but flagged, and counted in coverage
    let hidden = node(&b, "#sheet-hidden");
    let hm: Value = serde_json::from_str(hidden.metadata_json.as_deref().unwrap()).unwrap();
    assert_eq!(hm["hidden"], true);
    assert_eq!(file_meta(&b)["coverage"]["hidden_sheets"], 1);
}

#[test]
fn extraction_is_deterministic() {
    let bytes = docx_fixture();
    let a = run("a.docx", &bytes).unwrap();
    let b = run("a.docx", &bytes).unwrap();
    assert_eq!(a.nodes, b.nodes);
    assert_eq!(a.edges, b.edges);
    assert_eq!(
        a.fulltext
            .iter()
            .map(|f| (&f.node_id, &f.body))
            .collect::<Vec<_>>(),
        b.fulltext
            .iter()
            .map(|f| (&f.node_id, &f.body))
            .collect::<Vec<_>>()
    );
}

// ------------------------------------------------------------------ adverse

#[test]
fn malformed_and_truncated_inputs_fail_closed_without_panicking() {
    assert!(matches!(
        run("x.pdf", b"not a pdf"),
        Err(OfficeError::Malformed { format: "pdf", .. })
    ));
    assert!(matches!(
        run("x.pdf", b"%PDF-1.4\n garbage"),
        Err(OfficeError::Malformed { .. })
    ));
    let pdf = pdf_fixture(&[Some("t")]);
    assert!(run("x.pdf", &pdf[..pdf.len() / 2]).is_err());
    for (n, b) in [
        ("x.docx", docx_fixture()),
        ("x.pptx", pptx_fixture()),
        ("x.xlsx", xlsx_fixture(3)),
    ] {
        assert!(run(n, &b[..b.len() / 2]).is_err(), "{n} truncated");
        assert!(
            matches!(run(n, b"plain bytes"), Err(OfficeError::Malformed { .. })),
            "{n}"
        );
    }
    // a valid zip without the main part is malformed, not an empty success
    let empty = zip_of(&[("other.txt", "x")]);
    assert!(matches!(
        run("x.docx", &empty),
        Err(OfficeError::Malformed { format: "docx", .. })
    ));
    assert!(matches!(
        run("x.xlsx", &empty),
        Err(OfficeError::Malformed { format: "xlsx", .. })
    ));
    assert!(matches!(
        run("x.pptx", &empty),
        Err(OfficeError::Malformed { format: "pptx", .. })
    ));
    // broken XML inside a valid zip
    let bad = zip_of(&[("word/document.xml", "<w:document><w:p></w:document>")]);
    assert!(matches!(
        run("x.docx", &bad),
        Err(OfficeError::Malformed { .. })
    ));
}

#[test]
fn encrypted_pdf_is_rejected() {
    // Minimal hand-written PDF with an /Encrypt entry in the trailer.
    let pdf = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[]/Count 0>>endobj\n3 0 obj<</Filter/Standard/V 1/R 2/O(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)/U(bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb)/P -4>>endobj\ntrailer<</Root 1 0 R/Encrypt 3 0 R/Size 4/ID[(a)(b)]>>\n%%EOF";
    assert!(run("e.pdf", pdf).is_err());
}

#[test]
fn size_and_zip_limits_are_enforced() {
    let small = OfficeLimits {
        max_bytes: 100,
        ..OfficeLimits::default()
    };
    let r = extract(
        S,
        "a.docx",
        &docx_fixture(),
        &Limits::default(),
        &small,
        None,
    );
    assert!(matches!(r, Err(OfficeError::TooLarge { .. })));

    // a decompression bomb: tiny zip, huge part
    let big = "<w:document>".to_string() + &"<w:p/>".repeat(2_000_000) + "</w:document>";
    let bomb = zip_of(&[("word/document.xml", &big)]);
    assert!(
        bomb.len() < big.len() / 10,
        "fixture must actually compress"
    );
    let tight = OfficeLimits {
        max_part_bytes: 1024 * 1024,
        ..OfficeLimits::default()
    };
    let r = extract(S, "bomb.docx", &bomb, &Limits::default(), &tight, None);
    assert!(
        matches!(r, Err(OfficeError::LimitExceeded { format: "docx", .. })),
        "{r:?}"
    );

    let many = zip_of(
        &(0..20)
            .map(|i| (format!("p{i}.txt"), "x"))
            .map(|(n, b)| (Box::leak(n.into_boxed_str()) as &str, b))
            .collect::<Vec<_>>(),
    );
    let few = OfficeLimits {
        max_entries: 5,
        ..OfficeLimits::default()
    };
    assert!(matches!(
        extract(S, "m.xlsx", &many, &Limits::default(), &few, None),
        Err(OfficeError::LimitExceeded { .. })
    ));
}

#[test]
fn spreadsheet_cell_cap_and_pdf_page_cap_report_partial() {
    let tiny = OfficeLimits {
        max_cells: 10,
        ..OfficeLimits::default()
    };
    let b = extract(
        S,
        "q.xlsx",
        &xlsx_fixture(50),
        &Limits::default(),
        &tiny,
        None,
    )
    .unwrap();
    assert_eq!(file_meta(&b)["coverage"]["partial"], true);
    assert_eq!(file_meta(&b)["coverage"]["cells"], 10);

    let two = OfficeLimits {
        max_pages: 2,
        ..OfficeLimits::default()
    };
    let pdf = pdf_fixture(&[Some("a"), Some("b"), Some("c"), Some("d")]);
    let b = extract(S, "p.pdf", &pdf, &Limits::default(), &two, None).unwrap();
    let cov = &file_meta(&b)["coverage"];
    assert_eq!(cov["pages_beyond_limit"], 2);
    assert_eq!(cov["partial"], true);
    assert!(b
        .nodes
        .iter()
        .all(|n| !n.id.to_string().ends_with("#page-3")));
}

#[test]
fn xml_entities_dtds_and_external_relationships_are_never_expanded_or_followed() {
    // A billion-laughs style DTD and an external entity must not expand or fetch.
    let doc = r#"<?xml version="1.0"?><!DOCTYPE d [<!ENTITY a "AAAA"><!ENTITY b "&a;&a;&a;&a;"><!ENTITY x SYSTEM "file:///etc/passwd">]>
<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>safe &b; &x; text</w:t></w:r></w:p></w:body></w:document>"#;
    let b = run("x.docx", &zip_of(&[("word/document.xml", doc)])).unwrap();
    let all = b
        .fulltext
        .iter()
        .map(|f| f.body.clone())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(all.contains("safe") && all.contains("text"), "{all}");
    assert!(!all.contains("aaaa") && !all.contains("root:"), "{all}");
}

#[test]
fn node_cap_marks_truncation_instead_of_silently_dropping() {
    let l = Limits {
        max_nodes: 2,
        ..Limits::default()
    };
    let b = extract(
        S,
        "r.docx",
        &docx_fixture(),
        &l,
        &OfficeLimits::default(),
        None,
    )
    .unwrap();
    assert_eq!(file_meta(&b)["truncated"], true);
}

#[test]
fn cumulative_decompressed_bytes_across_parts_are_limited() {
    // Each part is small, but together they exceed the total budget.
    let tight = OfficeLimits {
        max_total_bytes: 400,
        ..OfficeLimits::default()
    };
    let r = extract(
        S,
        "q.xlsx",
        &xlsx_fixture(30),
        &Limits::default(),
        &tight,
        None,
    );
    assert!(
        matches!(r, Err(OfficeError::LimitExceeded { format: "xlsx", .. })),
        "{r:?}"
    );
}
