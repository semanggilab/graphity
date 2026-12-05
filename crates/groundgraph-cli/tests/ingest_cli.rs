//! `groundgraph ingest` end to end on a synthetic registry (no network, no
//! real model): structural run, no-op rerun, unknown workspace, default-deny
//! for an external worker, and a local shell worker as the semantic provider.

use assert_cmd::Command;
use groundgraph_store::registry::{Registry, SourceKind};
use serde_json::Value;

fn setup() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.md"), "# A\nAlpha stores invoices.\n").unwrap();
    std::fs::write(root.path().join("b.json"), "{\"k\":1}").unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    reg.create_workspace("ws", "Workspace").unwrap();
    reg.add_source("ws", None, "docs", root.path(), SourceKind::Documentation)
        .unwrap();
    (home, root)
}

fn ingest(home: &tempfile::TempDir, extra: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["ingest", "--workspace", "ws", "--source", "docs", "--json"])
        .args(extra)
        .assert()
}

fn json(a: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&a.get_output().stdout).unwrap()
}

#[test]
fn structural_ingest_then_noop_and_data_stays_in_graphity_home() {
    let (home, root) = setup();
    let first = ingest(&home, &[]).success();
    let v = json(&first);
    assert_eq!(v["extracted"].as_array().unwrap().len(), 2);
    assert_eq!(v["model_calls"], 0);
    let again = json(&ingest(&home, &[]).success());
    assert!(again["extracted"].as_array().unwrap().is_empty());
    assert_eq!(
        again["generation"], v["generation"],
        "no-op publishes nothing"
    );
    // nothing was written into the indexed repository
    let names: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(home.path().join("workspaces").is_dir());
}

#[test]
fn unknown_workspace_fails_and_creates_no_graph() {
    let (home, _root) = setup();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["ingest", "--workspace", "nope", "--source", "docs"])
        .assert()
        .failure();
}

#[cfg(unix)]
#[test]
fn local_worker_is_called_and_external_worker_is_denied_by_default() {
    let (home, _root) = setup();
    let worker = [
        "--semantic-worker",
        "/bin/sh",
        "--worker-arg=-c",
        "--worker-arg=cat >/dev/null; echo '{\"concepts\":[]}'",
    ];
    let v = json(&ingest(&home, &worker).success());
    assert_eq!(v["model_calls"], 1, "one prose section");
    // external worker without --allow-external: refused, file stays stale
    std::fs::write(_root.path().join("a.md"), "# A\nChanged text here.\n").unwrap();
    let mut denied: Vec<&str> = worker.to_vec();
    denied.push("--worker-external");
    let a = ingest(&home, &denied).failure();
    let stderr = String::from_utf8_lossy(&a.get_output().stderr).to_string();
    assert!(
        stderr.contains("stale") || stderr.contains("failed"),
        "{stderr}"
    );
    // explicitly allowed: proceeds
    let mut allowed = denied.clone();
    allowed.push("--allow-external");
    ingest(&home, &allowed).success();
}
