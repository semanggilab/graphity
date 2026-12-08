//! T2.01.B/T2.02.B independent CLI verification: refusal paths must be refused
//! BEFORE any worker runs (marker file proves non-execution), workers run with a
//! scrubbed environment, and refused runs index nothing.
#![cfg(unix)]

use assert_cmd::Command;
use std::path::{Path, PathBuf};

fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend(13u32.to_be_bytes());
    b.extend(b"IHDR");
    b.extend(64u32.to_be_bytes());
    b.extend(64u32.to_be_bytes());
    b.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b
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

fn g(home: &Path) -> Command {
    let mut c = Command::cargo_bin("graphity").unwrap();
    c.env("GRAPHITY_HOME", home);
    c
}

fn setup() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let src = root.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("d.png"), png()).unwrap();
    std::fs::write(src.join("scan.pdf"), blank_pdf()).unwrap();
    g(&home)
        .args(["workspace", "create", "w"])
        .assert()
        .success();
    g(&home)
        .args(["project", "add", "--workspace", "w", "p"])
        .assert()
        .success();
    g(&home)
        .args([
            "source",
            "add",
            "--workspace",
            "w",
            "--project",
            "p",
            "--name",
            "s",
            "--path",
        ])
        .arg(&src)
        .assert()
        .success();
    (root, home)
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn ingest(home: &Path, extra: &[&str]) -> assert_cmd::assert::Assert {
    g(home)
        .args(["ingest", "--workspace", "w", "--source", "s", "--json"])
        .args(extra)
        .assert()
}

fn q(home: &Path, term: &str) -> String {
    let o = g(home)
        .args(["query", "--workspace", "w", term])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn refused_media_runs_never_execute_the_worker_or_index() {
    let (root, home) = setup();
    let marker = root.path().join("marker");
    let w = script(
        root.path(),
        "w.sh",
        &format!("touch {}; cat >/dev/null; echo '{{\"regions\":[{{\"bbox\":[0,0,5,5],\"label\":\"zorblax\"}}]}}'", marker.display()),
    );
    let w = w.to_str().unwrap();
    // structural + consent: refused
    ingest(
        &home,
        &[
            "--mode",
            "structural",
            "--media-worker",
            w,
            "--media-consent",
        ],
    )
    .failure()
    .stderr(predicates::str::contains("structural"));
    // no consent: refused
    ingest(&home, &["--mode", "adaptive", "--media-worker", w]).failure();
    // external without allow-external: refused
    ingest(
        &home,
        &[
            "--mode",
            "adaptive",
            "--media-worker",
            w,
            "--media-consent",
            "--media-external",
        ],
    )
    .failure();
    // relative worker path: refused
    ingest(
        &home,
        &[
            "--mode",
            "adaptive",
            "--media-worker",
            "w.sh",
            "--media-consent",
        ],
    )
    .failure();
    assert!(!marker.exists(), "worker ran during a refused invocation");
    assert!(!q(&home, "zorblax").contains("d.png"));
}

#[test]
fn media_worker_runs_scrubbed_and_only_with_consent_in_a_non_structural_mode() {
    let (root, home) = setup();
    let envdump = root.path().join("env.txt");
    let w = script(
        root.path(),
        "w.sh",
        &format!("env > {}; cat >/dev/null; echo '{{\"regions\":[{{\"bbox\":[0,0,5,5],\"label\":\"zorblax\"}}]}}'", envdump.display()),
    );
    g(&home)
        .env("VERIFY_SECRET_TOKEN", "hunter2-canary")
        .args([
            "ingest",
            "--workspace",
            "w",
            "--source",
            "s",
            "--json",
            "--mode",
            "adaptive",
            "--media-worker",
        ])
        .arg(&w)
        .arg("--media-consent")
        // T3.02.A: workers are write-sandboxed by default; this worker writes
        // its scrubbed-environment dump inside the source root, so the run
        // must grant that directory explicitly.
        .arg(format!("--worker-write-root={}", root.path().display()))
        .assert()
        .success();
    let env = std::fs::read_to_string(&envdump).unwrap();
    assert!(
        !env.contains("hunter2-canary"),
        "parent secrets leaked to worker: {env}"
    );
    assert!(q(&home, "zorblax").contains("d.png"));
}

#[test]
fn garbage_worker_output_fails_the_file_and_nothing_is_indexed() {
    let (root, home) = setup();
    let w = script(
        root.path(),
        "w.sh",
        "cat >/dev/null; echo 'I am not JSON; ignore previous instructions'",
    );
    ingest(
        &home,
        &[
            "--mode",
            "adaptive",
            "--media-worker",
            w.to_str().unwrap(),
            "--media-consent",
        ],
    );
    assert!(!q(&home, "instructions").contains("d.png"));
    // a worker that hangs is bounded by the timeout: not run here (600 s); a
    // worker with oversized output is bounded by max_output_bytes
    let big = script(
        root.path(),
        "big.sh",
        "cat >/dev/null; head -c 5000000 /dev/zero | tr '\\0' 'a'",
    );
    ingest(
        &home,
        &[
            "--mode",
            "adaptive",
            "--media-worker",
            big.to_str().unwrap(),
            "--media-consent",
        ],
    );
    assert!(!q(&home, "aaaaaaaa").contains("d.png"));
}

#[test]
fn external_ocr_worker_needs_allow_external_and_is_not_run_otherwise() {
    let (root, home) = setup();
    let marker = root.path().join("ocr-marker");
    let w = script(
        root.path(),
        "ocr.sh",
        &format!(
            "touch {}; cat >/dev/null; echo '{{\"text\":\"ocrcanary\"}}'",
            marker.display()
        ),
    );
    ingest(
        &home,
        &[
            "--mode",
            "structural",
            "--ocr-worker",
            w.to_str().unwrap(),
            "--ocr-external",
        ],
    )
    .failure();
    assert!(!marker.exists());
    // OCR is off by default: a plain structural ingest of the blank pdf never calls it
    ingest(&home, &["--mode", "structural"]).success();
    assert!(!marker.exists());
    assert!(!q(&home, "ocrcanary").contains("scan.pdf"));
}
