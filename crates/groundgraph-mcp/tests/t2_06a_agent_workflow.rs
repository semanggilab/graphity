//! T2.06.A MCP: agents consume freshness and evidence through read-only tools.
use assert_cmd::Command;
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;

fn call(home: &std::path::Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let input: String = calls
        .iter()
        .enumerate()
        .map(|(i, (n, a))| format!("{}\n", json!({"jsonrpc":"2.0","id":i+1,"method":"tools/call","params":{"name":n,"arguments":a}})))
        .collect();
    let out = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home)
        .write_stdin(input)
        .assert()
        .success();
    String::from_utf8(out.get_output().stdout.clone())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
fn payload(v: &Value) -> Value {
    serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap_or("null"))
        .unwrap_or(Value::Null)
}

#[test]
fn agent_tools_expose_status_intel_and_snapshots_read_only() {
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let src = tempfile::tempdir().unwrap();
    std::fs::write(
        src.path().join("REQ.md"),
        "# R1 Login\n\nquasar login flow.\n",
    )
    .unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.create_workspace("other", "Other").unwrap();
    let s = reg
        .add_source(&ws.id, None, "repo", src.path(), SourceKind::Documentation)
        .unwrap();
    let mut st = Store::open(reg.workspace_db_path(&ws)).unwrap();
    st.migrate().unwrap();
    ingest_structural(&mut st, &s.id, &s.root_path, &IngestOptions::default()).unwrap();
    st.snapshot_create(&s.id, "base", None).unwrap();
    drop(st);
    let r = call(
        home.path(),
        &[
            ("get_status_event", json!({"workspace":"w"})),
            ("intel_report", json!({"workspace":"w"})),
            ("list_snapshots", json!({"workspace":"w"})),
            (
                "query_snapshot",
                json!({"workspace":"w","snapshot":"base","query":"quasar"}),
            ),
            (
                "diff_snapshots",
                json!({"workspace":"w","from":"base","to":"base"}),
            ),
            (
                "plan_verification",
                json!({"workspace":"w","requirement_ids":["R1"],"changed_paths":["REQ.md"]}),
            ),
            ("get_status_event", json!({"workspace":"unknown"})),
            (
                "query_snapshot",
                json!({"workspace":"other","snapshot":"base","query":"quasar"}),
            ),
            ("intel_report", json!({})),
        ],
    );
    let ev = payload(&r[0]);
    assert_eq!(ev["event"], "graphity.status.v1");
    assert_eq!(ev["freshness"], "unknown");
    assert_eq!(payload(&r[1])["traceability"]["total"], 1);
    assert_eq!(payload(&r[2])["snapshots"][0]["label"], "base");
    let q = payload(&r[3]);
    assert!(!q["results"].as_array().unwrap().is_empty());
    assert!(q["warnings"][0].as_str().unwrap().contains("historical"));
    assert_eq!(payload(&r[4])["counts"]["nodes_added"], 0);
    let plan = payload(&r[5]);
    assert_eq!(plan["verification_status"], "not_verified");
    assert_eq!(plan["ready_for_review"], false);
    // unknown workspace, cross-workspace snapshot use and missing args fail closed
    assert!(
        r[6]["error"].is_object() || r[6]["result"]["isError"] == true,
        "{}",
        r[6]
    );
    assert!(
        r[7]["error"].is_object() || r[7]["result"]["isError"] == true,
        "{}",
        r[7]
    );
    assert!(
        r[8]["error"].is_object() || r[8]["result"]["isError"] == true,
        "{}",
        r[8]
    );
}

#[test]
fn agent_tools_are_listed_without_write_authority() {
    let home = tempfile::tempdir().unwrap();
    let out = Command::cargo_bin("groundgraph-mcp")
        .unwrap()
        .arg("--graphity")
        .env("GRAPHITY_HOME", home.path())
        .env_remove("GRAPHITY_MCP_ALLOW_WRITE")
        .write_stdin(format!(
            "{}\n",
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
        ))
        .assert()
        .success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for n in [
        "get_status_event",
        "plan_verification",
        "intel_report",
        "list_snapshots",
        "query_snapshot",
        "diff_snapshots",
    ] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }
    assert!(
        !names.contains(&"snapshot_create") && !names.contains(&"release"),
        "no mutating agent tools"
    );
}
