//! T2.05.A CLI: `intel` reports gaps with evidence and fails closed on bad input.
use assert_cmd::Command;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;

#[test]
fn intel_reports_gaps_rules_and_test_selection() {
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let src = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(src.path().join("src/auth")).unwrap();
    std::fs::write(
        src.path().join("REQ.md"),
        "# R1 Login\n\nUses `verify_login`.\n\n# R2 Export\n\nNothing yet.\n",
    )
    .unwrap();
    std::fs::write(
        src.path().join("src/auth/mod.rs"),
        "pub fn verify_login() -> bool { true }\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::cargo_bin("groundgraph")
            .unwrap()
            .env("GRAPHITY_HOME", home.path())
            .args(args)
            .assert()
    };
    run(&["workspace", "create", "w", "--name", "W"]).success();
    run(&[
        "source",
        "add",
        "--workspace",
        "w",
        "--name",
        "repo",
        "--path",
        src.path().to_str().unwrap(),
    ])
    .success();
    run(&[
        "ingest",
        "--workspace",
        "w",
        "--source",
        "repo",
        "--mode",
        "structural",
    ])
    .success();
    let rules = home.path().join("rules.json");
    std::fs::write(&rules, r#"{"sensitive_prefixes":["src/auth/"]}"#).unwrap();
    let out = run(&[
        "intel",
        "--workspace",
        "w",
        "--rules",
        rules.to_str().unwrap(),
        "--changed",
        "src/auth/mod.rs",
        "--changed",
        "src/nope.rs",
    ])
    .success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["traceability"]["total"], 2);
    assert_eq!(
        v["traceability"]["traced"], 0,
        "no verification link exists"
    );
    assert_eq!(v["test_selection"]["fallback_full_suite"], true);
    assert_eq!(v["test_selection"]["unindexed_paths"][0], "src/nope.rs");
    assert_eq!(
        v["security"][0]["finding"],
        "sensitive_code_without_linked_test"
    );
    assert_eq!(v["partial"], true);
    // bad rules, unknown workspace and unknown baseline fail closed
    std::fs::write(&rules, r#"{"nope":1}"#).unwrap();
    run(&[
        "intel",
        "--workspace",
        "w",
        "--rules",
        rules.to_str().unwrap(),
    ])
    .failure();
    run(&["intel", "--workspace", "missing"]).failure();
    run(&[
        "intel",
        "--workspace",
        "w",
        "--baseline",
        "no-such-snapshot",
    ])
    .failure();
}
