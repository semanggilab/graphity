//! CLI e2e tests for `graphity candidate` and `graphity logic`.
//!
//! Uses the pixcraft_iap fixture because it ships `business_logic.yaml` candidates.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::str::contains;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("pixcraft_iap")
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn bootstrap(tmp_root: &Path) {
    copy_dir(&fixture_path(), tmp_root);
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp_root)
        .arg("init")
        .assert()
        .success();
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp_root)
        .arg("index")
        .assert()
        .success();
}

#[test]
fn candidate_list_shows_chinese_pending_review_items() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["candidate", "list"])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(
        stdout.contains("Graphity candidate review list"),
        "missing list header: {stdout}",
    );
    assert!(
        stdout.contains("pending"),
        "missing pending marker: {stdout}"
    );
    assert!(
        stdout.contains("complete_purchase_unlocks_pro"),
        "missing fixture candidate id: {stdout}",
    );
    assert!(
        stdout.contains("open questions"),
        "should present open questions: {stdout}",
    );
}

#[test]
fn candidate_show_renders_full_chinese_detail() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["candidate", "show", "restore_purchases_is_incomplete"])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(
        stdout.contains("candidate:"),
        "missing candidate header: {stdout}"
    );
    assert!(
        stdout.contains("business description:"),
        "missing business description: {stdout}",
    );
    assert!(
        stdout.contains("evidence"),
        "missing evidence section: {stdout}"
    );
    assert!(
        stdout.contains("open questions"),
        "missing open questions section: {stdout}",
    );
}

#[test]
fn candidate_review_writes_status_and_round_trips_through_list() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args([
            "candidate",
            "review",
            "restore_purchases_is_incomplete",
            "--needs-changes",
            "--note",
            "add unit tests first",
            "--reviewer",
            "qjs",
            "--answer",
            "Is restoration handled elsewhere (e.g. on app start by reading Hive)?",
        ])
        .assert()
        .success()
        .stdout(contains("state = needs_changes"));

    let yaml_path = tmp
        .path()
        .join(".groundgraph/candidates/business_logic.yaml");
    let yaml = std::fs::read_to_string(&yaml_path).unwrap();
    assert!(
        yaml.contains("status: needs_changes"),
        "YAML should contain the new status:\n{yaml}",
    );
    assert!(
        yaml.contains("add unit tests first"),
        "YAML should contain the reviewer note:\n{yaml}",
    );

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["candidate", "show", "restore_purchases_is_incomplete"])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(
        stdout.contains("state: needs changes"),
        "show should display needs changes: {stdout}",
    );
    assert!(
        stdout.contains("add unit tests first"),
        "show should present the note: {stdout}"
    );
}

#[test]
fn candidate_review_requires_a_verdict_flag() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["candidate", "review", "restore_purchases_is_incomplete"])
        .assert()
        .failure();
    let stderr = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(
        stderr.contains("--accept") && stderr.contains("--reject"),
        "should demand a verdict: {stderr}",
    );
}

#[test]
fn candidate_review_unknown_id_fails_with_helpful_message() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args([
            "candidate",
            "review",
            "no_such_candidate",
            "--accept",
            "--note",
            "x",
        ])
        .assert()
        .failure();
    let stderr = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(
        stderr.contains("no_such_candidate"),
        "stderr should mention the unknown candidate: {stderr}",
    );
}

#[test]
fn logic_reports_candidates_as_candidate_only_then_confirmed_link_after_review() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["logic"])
        .assert();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(
        stdout.contains("Graphity logic confidence report"),
        "missing list header: {stdout}",
    );
    assert!(
        stdout.contains("complete_purchase_unlocks_pro"),
        "should mention the candidate id: {stdout}",
    );
    assert!(
        stdout.contains("AI candidate (unreviewed)") || stdout.contains("candidate"),
        "should be labelled AI candidate: {stdout}",
    );

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args([
            "candidate",
            "review",
            "complete_purchase_unlocks_pro",
            "--accept",
            "--note",
            "confirm",
        ])
        .assert()
        .success();

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["logic"])
        .assert();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(
        stdout.contains("confirmed"),
        "logic report should show confirmed after review: {stdout}",
    );
}

#[test]
fn logic_only_risks_filters_out_confirmed_link() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args([
            "candidate",
            "review",
            "complete_purchase_unlocks_pro",
            "--accept",
        ])
        .assert()
        .success();

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args(["logic", "--only-risks", "--json"])
        .assert();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let report: serde_json::Value =
        serde_json::from_str(&stdout).expect("--json should produce parseable JSON");
    for item in report["items"].as_array().unwrap() {
        let verdict = item["verdict"].as_str().unwrap();
        assert_ne!(
            verdict, "confirmed_link",
            "--only-risks must not include confirmed_link: {item:?}",
        );
    }
}

#[test]
fn graph_accepts_include_candidates_false_and_hides_candidates() {
    let tmp = tempfile::TempDir::new().unwrap();
    bootstrap(tmp.path());

    let assert = Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(tmp.path())
        .args([
            "graph",
            "--format",
            "json",
            "--view",
            "business",
            "--include-candidates=false",
        ])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("graph json should parse");
    let nodes = view["nodes"].as_array().expect("nodes should be an array");
    assert!(
        nodes
            .iter()
            .all(|node| node["kind"].as_str() != Some("business_candidate")),
        "--include-candidates=false should hide every business_candidate node: {stdout}",
    );
}
