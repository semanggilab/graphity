//! T2.01 / R13: Office/PDF files flow through the real ingest pipeline —
//! incremental, searchable through FTS, size-limited, OCR opt-in and part of the
//! extractor fingerprint.

use std::io::Write;
use std::path::Path;

use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::office_extract::{OcrHandle, OcrProvider};
use groundgraph_store::Store;

const S: &str = "11111111-1111-4111-8111-111111111111";

fn docx(text: &str) -> Vec<u8> {
    let doc = format!(
        r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Plan</w:t></w:r></w:p><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    w.write_all(doc.as_bytes()).unwrap();
    w.finish().unwrap().into_inner()
}

fn store(dir: &Path) -> Store {
    let mut s = Store::open(dir.join("g.sqlite")).unwrap();
    s.migrate().unwrap();
    s
}

fn fts_hits(s: &Store, term: &str) -> i64 {
    s.connection()
        .query_row(
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH ?1",
            [term],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn office_files_are_incremental_searchable_and_deletable() {
    let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(r.path().join("plan.docx"), docx("zebrafish rollout")).unwrap();
    std::fs::write(r.path().join("note.md"), "# N\nplain\n").unwrap();
    let mut s = store(d.path());
    let o = IngestOptions::default();
    let one = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert_eq!(one.index.extracted.len(), 2, "{one:?}");
    assert!(one.index.failed.is_empty(), "{:?}", one.index.failed);
    assert_eq!(fts_hits(&s, "zebrafish"), 1);
    let g = s.current_generation().unwrap();
    // no-op: nothing extracted, no new generation
    let two = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert!(two.index.extracted.is_empty());
    assert_eq!(s.current_generation().unwrap(), g);
    // edit only the docx
    std::fs::write(r.path().join("plan.docx"), docx("narwhal rollout")).unwrap();
    let three = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert_eq!(three.index.extracted, ["plan.docx"]);
    assert_eq!(fts_hits(&s, "zebrafish"), 0, "stale contribution removed");
    assert_eq!(fts_hits(&s, "narwhal"), 1);
    // delete
    std::fs::remove_file(r.path().join("plan.docx")).unwrap();
    let four = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert_eq!(four.index.removed, ["plan.docx"]);
    assert_eq!(fts_hits(&s, "narwhal"), 0);
}

#[test]
fn corrupt_office_file_is_failed_and_stale_not_silently_indexed() {
    let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(r.path().join("bad.docx"), b"this is not a zip").unwrap();
    let mut s = store(d.path());
    let rep = ingest_structural(&mut s, S, r.path(), &IngestOptions::default()).unwrap();
    assert_eq!(rep.index.failed.len(), 1, "{rep:?}");
    assert!(
        rep.index.failed[0].1.contains("malformed"),
        "{:?}",
        rep.index.failed
    );
    assert!(rep.index.extracted.is_empty());
}

#[test]
fn oversized_office_file_is_skipped_by_the_scanner() {
    let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(r.path().join("big.docx"), docx(&"x ".repeat(4000))).unwrap();
    let mut s = store(d.path());
    let mut o = IngestOptions::default();
    o.scan.max_office_bytes = 100;
    o.scan.max_file_bytes = 100;
    let rep = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert!(
        rep.skipped
            .iter()
            .any(|(p, why)| p == "big.docx" && why.contains("too large")),
        "{:?}",
        rep.skipped
    );
    assert!(rep.index.extracted.is_empty());
}

#[test]
fn ocr_setting_is_part_of_the_fingerprint_so_toggling_it_reextracts_pdfs() {
    struct Mock;
    impl OcrProvider for Mock {
        fn name(&self) -> &str {
            "mock"
        }
        fn recognize_page(&self, _: &[u8], page: u32) -> Result<String, String> {
            Ok(format!("ocrtext{page}"))
        }
    }
    let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // a PDF whose only page has an empty content stream (needs OCR)
    let mut doc = lopdf::Document::with_version("1.5");
    let pages = doc.new_object_id();
    let cid = doc.add_object(lopdf::Stream::new(lopdf::dictionary! {}, Vec::new()));
    let pid = doc.add_object(lopdf::dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>cid,"MediaBox"=>vec![0.into(),0.into(),10.into(),10.into()]});
    doc.objects.insert(pages, lopdf::Object::Dictionary(lopdf::dictionary! {"Type"=>"Pages","Kids"=>vec![lopdf::Object::Reference(pid)],"Count"=>1}));
    let cat = doc.add_object(lopdf::dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", cat);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    std::fs::write(r.path().join("scan.pdf"), bytes).unwrap();

    let mut s = store(d.path());
    let off = ingest_structural(&mut s, S, r.path(), &IngestOptions::default()).unwrap();
    assert_eq!(off.index.extracted, ["scan.pdf"]);
    assert_eq!(fts_hits(&s, "ocrtext1"), 0);
    let noop = ingest_structural(&mut s, S, r.path(), &IngestOptions::default()).unwrap();
    assert!(noop.index.extracted.is_empty());
    let o = IngestOptions {
        ocr: OcrHandle(Some(std::sync::Arc::new(Mock))),
        ..IngestOptions::default()
    };
    let on = ingest_structural(&mut s, S, r.path(), &o).unwrap();
    assert_eq!(
        on.index.extracted,
        ["scan.pdf"],
        "enabling OCR must re-extract"
    );
    assert_eq!(fts_hits(&s, "ocrtext1"), 1);
}
