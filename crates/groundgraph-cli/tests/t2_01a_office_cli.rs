//! T2.01 / R13: the CLI ingests Office/PDF sources, OCR is opt-in, and an
//! off-machine OCR worker needs explicit workspace-policy consent.

use assert_cmd::Command;
use std::io::Write;

fn docx() -> Vec<u8> {
    let doc = r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Plan</w:t></w:r></w:p><w:p><w:r><w:t>vermilion kickoff</w:t></w:r></w:p></w:body></w:document>"#;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    w.write_all(doc.as_bytes()).unwrap();
    w.finish().unwrap().into_inner()
}

fn blank_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.5");
    let pages = doc.new_object_id();
    let cid = doc.add_object(lopdf::Stream::new(lopdf::dictionary! {}, Vec::new()));
    let pid = doc.add_object(lopdf::dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>cid,"MediaBox"=>vec![0.into(),0.into(),10.into(),10.into()]});
    doc.objects.insert(pages, lopdf::Object::Dictionary(lopdf::dictionary! {"Type"=>"Pages","Kids"=>vec![lopdf::Object::Reference(pid)],"Count"=>1}));
    let cat = doc.add_object(lopdf::dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", cat);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let src = root.path().join("docs");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("plan.docx"), docx()).unwrap();
    std::fs::write(src.join("scan.pdf"), blank_pdf()).unwrap();
    let run = |args: &[&str]| {
        Command::cargo_bin("groundgraph")
            .unwrap()
            .env("GRAPHITY_HOME", &home)
            .args(args)
            .assert()
            .success();
    };
    run(&["workspace", "create", "w"]);
    run(&["project", "add", "--workspace", "w", "p"]);
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", &home)
        .args([
            "source",
            "add",
            "--workspace",
            "w",
            "--project",
            "p",
            "--name",
            "docs",
            "--path",
        ])
        .arg(&src)
        .assert()
        .success();
    (root, home)
}

fn q(home: &std::path::Path, term: &str) -> String {
    let out = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(["query", "--workspace", "w", term])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
#[cfg(unix)]
fn office_ingest_is_searchable_and_ocr_is_opt_in() {
    let (_root, home) = setup();
    let ingest = |extra: &[&str]| {
        Command::cargo_bin("groundgraph")
            .unwrap()
            .env("GRAPHITY_HOME", &home)
            .args([
                "ingest",
                "--workspace",
                "w",
                "--source",
                "docs",
                "--mode",
                "structural",
            ])
            .args(extra)
            .assert()
    };
    ingest(&[]).success();
    let hit = q(&home, "vermilion");
    assert!(hit.contains("plan.docx"), "{hit}");
    assert!(
        !q(&home, "ocrmarker").contains("scan.pdf"),
        "OCR must be off by default"
    );

    // opt in: a local worker returns text for the page
    ingest(&[
        "--ocr-worker",
        "/bin/sh",
        "--ocr-worker-arg=-c",
        "--ocr-worker-arg=cat >/dev/null; echo '{\"text\":\"ocrmarker words\"}'",
    ])
    .success();
    let hit = q(&home, "ocrmarker");
    assert!(hit.contains("scan.pdf") && hit.contains("Page 1"), "{hit}");
}

#[test]
#[cfg(unix)]
fn external_ocr_requires_explicit_policy_consent() {
    let (_root, home) = setup();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", &home)
        .args([
            "ingest",
            "--workspace",
            "w",
            "--source",
            "docs",
            "--mode",
            "structural",
            "--ocr-worker",
            "/bin/true",
            "--ocr-external",
        ])
        .assert()
        .failure()
        .stderr(predicates::str::contains("--allow-external"));
}
