//! T2.06.B: adversarial MCP agent-tool calls must fail closed and stay in scope.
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
fn failed(v: &Value) -> bool {
    v["error"].is_object() || v["result"]["isError"] == true
}
fn payload(v: &Value) -> Value {
    serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap_or("null"))
        .unwrap_or(Value::Null)
}

#[test]
fn agent_tools_reject_malformed_input_and_respect_project_scope() {
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(a.path().join("A.md"), "# R1 One\n\nalphatoken\n").unwrap();
    std::fs::write(b.path().join("B.md"), "# R2 Two\n\nbetatoken\n").unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_project("w", "p1", "P1").unwrap();
    reg.add_project("w", "p2", "P2").unwrap();
    let sa = reg
        .add_source(
            &ws.id,
            Some("p1"),
            "sa",
            a.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let sb = reg
        .add_source(
            &ws.id,
            Some("p2"),
            "sb",
            b.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let mut st = Store::open(reg.workspace_db_path(&ws)).unwrap();
    st.migrate().unwrap();
    for s in [&sa, &sb] {
        ingest_structural(&mut st, &s.id, &s.root_path, &IngestOptions::default()).unwrap();
    }
    st.snapshot_create(&sb.id, "bsnap", None).unwrap();
    drop(st);
    let r = call(
        home.path(),
        &[
            (
                "intel_report",
                json!({"workspace":"w","changed_paths":[123]}),
            ),
            (
                "intel_report",
                json!({"workspace":"w","project":"p1","baseline":"bsnap"}),
            ),
            (
                "plan_verification",
                json!({"workspace":"w","project":"p1","baseline":"bsnap","requirement_ids":["R1"]}),
            ),
            (
                "query_snapshot",
                json!({"workspace":"w","snapshot":"bsnap","query":"betatoken","limit":1000}),
            ),
            (
                "query_snapshot",
                json!({"workspace":"w","snapshot":"bsnap","query":"betatoken","limit":0}),
            ),
            (
                "intel_report",
                json!({"workspace":"w","rules_json":"{\"nope\":1}"}),
            ),
            (
                "intel_report",
                json!({"workspace":"w","changed_paths":["../../etc/passwd"]}),
            ),
            (
                "get_status_event",
                json!({"workspace":"w","since_generation":-1}),
            ),
            (
                "diff_snapshots",
                json!({"workspace":"w","from":"bsnap","to":"missing"}),
            ),
        ],
    );
    assert!(
        failed(&r[0]),
        "non-string changed_paths silently accepted: {}",
        r[0]
    );
    assert!(
        failed(&r[1]),
        "baseline from another project leaked into a project-scoped drift run: {}",
        r[1]
    );
    assert!(
        failed(&r[2]),
        "baseline from another project accepted by plan_verification: {}",
        r[2]
    );
    assert!(failed(&r[3]) && failed(&r[4]));
    assert!(failed(&r[5]));
    // traversal-looking path is just an unindexed path: must force the full suite
    let ts = payload(&r[6]);
    assert_eq!(ts["test_selection"]["fallback_full_suite"], true);
    assert!(failed(&r[7]));
    assert!(failed(&r[8]));
}
