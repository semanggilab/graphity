//! T2.06.A CLI: events, verify-plan, onboard and release (R18/V18).
use assert_cmd::Command;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn run(home: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(args)
        .assert()
}
fn j(a: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&a.get_output().stdout).unwrap()
}
fn home() -> tempfile::TempDir {
    let h = tempfile::tempdir().unwrap();
    std::fs::set_permissions(h.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    h
}

#[test]
fn onboarding_plans_without_writing_then_applies_with_submodules_separate() {
    let h = home();
    let repo = tempfile::tempdir().unwrap();
    let r = repo.path();
    std::fs::create_dir_all(r.join("src")).unwrap();
    std::fs::create_dir_all(r.join("libs/dep")).unwrap();
    std::fs::create_dir_all(r.join(".git")).unwrap();
    std::fs::create_dir_all(r.join("node_modules/x")).unwrap();
    std::fs::write(r.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(r.join("README.md"), "# T\n").unwrap();
    std::fs::write(r.join("libs/dep/d.rs"), "pub fn d() {}\n").unwrap();
    std::fs::write(r.join("node_modules/x/j.js"), "x\n").unwrap();
    std::fs::write(r.join(".gitmodules"), "[submodule \"dep\"]\n\tpath = libs/dep\n\turl = x\n[submodule \"evil\"]\n\tpath = ../outside\n").unwrap();
    run(h.path(), &["workspace", "create", "w", "--name", "W"]).success();
    let before: Vec<_> = walk(r);
    let out = j(&run(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "w",
            "--path",
            r.to_str().unwrap(),
            "--name",
            "My Repo",
        ],
    )
    .success());
    assert_eq!(out["applied"], false);
    assert_eq!(walk(r), before, "planning must not touch the repository");
    let plan = &out["plan"];
    assert_eq!(
        plan["code_files"], 1,
        "node_modules and submodule excluded: {plan}"
    );
    assert_eq!(plan["submodules"], serde_json::json!(["libs/dep"]));
    assert_eq!(plan["suggested_sources"].as_array().unwrap().len(), 2);
    assert_eq!(plan["suggested_sources"][0]["slug"], "my-repo");
    // nothing was registered by the plan
    assert_eq!(
        j(&run(h.path(), &["source", "views", "--workspace", "w"]).success()),
        Value::Array(vec![])
    );
    let applied = j(&run(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "w",
            "--path",
            r.to_str().unwrap(),
            "--name",
            "My Repo",
            "--apply",
        ],
    )
    .success());
    assert_eq!(applied["registered"].as_array().unwrap().len(), 2);
    assert_eq!(walk(r), before, "applying registers metadata only");
    // second apply conflicts (duplicate roots) instead of silently duplicating
    run(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "w",
            "--path",
            r.to_str().unwrap(),
            "--name",
            "My Repo",
            "--apply",
        ],
    )
    .failure();
    run(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "missing",
            "--path",
            r.to_str().unwrap(),
            "--name",
            "x",
            "--apply",
        ],
    )
    .failure();
}

fn walk(p: &Path) -> Vec<String> {
    let mut v = Vec::new();
    for e in walkdir(p) {
        v.push(e);
    }
    v.sort();
    v
}
fn walkdir(p: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(p).unwrap().flatten() {
        let path = e.path();
        let m = std::fs::symlink_metadata(&path).unwrap();
        out.push(format!("{}:{}", path.display(), m.len()));
        if m.is_dir() {
            out.extend(walkdir(&path));
        }
    }
    out
}

fn indexed() -> (tempfile::TempDir, tempfile::TempDir) {
    let h = home();
    let src = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(src.path().join("src")).unwrap();
    std::fs::write(
        src.path().join("REQ.md"),
        "# R1 Login\n\nUses `verify_login`.\n\n# R2 Export\n\nNothing yet.\n",
    )
    .unwrap();
    std::fs::write(
        src.path().join("src/lib.rs"),
        "pub fn verify_login() -> bool { true }\n",
    )
    .unwrap();
    run(h.path(), &["workspace", "create", "w", "--name", "W"]).success();
    run(
        h.path(),
        &[
            "source",
            "add",
            "--workspace",
            "w",
            "--name",
            "repo",
            "--path",
            src.path().to_str().unwrap(),
        ],
    )
    .success();
    run(
        h.path(),
        &[
            "ingest",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--mode",
            "structural",
        ],
    )
    .success();
    (h, src)
}

#[test]
fn events_report_generation_changes_and_stale_files() {
    let (h, src) = indexed();
    let e1 = j(&run(h.path(), &["events", "--workspace", "w"]).success());
    assert_eq!(e1["event"], "graphity.status.v1");
    assert_eq!(e1["freshness"], "unknown");
    let g = e1["generation"].as_i64().unwrap();
    assert!(g > 0);
    assert_eq!(e1["sources"][0]["indexed_files"], 2);
    assert_eq!(
        j(&run(
            h.path(),
            &[
                "events",
                "--workspace",
                "w",
                "--since-generation",
                &g.to_string()
            ]
        )
        .success())["changed"],
        false
    );
    std::fs::write(src.path().join("n.md"), "# N\n\nnew\n").unwrap();
    run(
        h.path(),
        &[
            "ingest",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--mode",
            "structural",
        ],
    )
    .success();
    let e2 = j(&run(
        h.path(),
        &[
            "events",
            "--workspace",
            "w",
            "--since-generation",
            &g.to_string(),
        ],
    )
    .success());
    assert_eq!(e2["changed"], true);
    assert!(e2["generation"].as_i64().unwrap() > g);
    run(h.path(), &["events", "--workspace", "nope"]).failure();
}

#[test]
fn verify_plan_blocks_untraced_requirements_and_never_claims_verified() {
    let (h, _src) = indexed();
    let p = j(&run(
        h.path(),
        &[
            "verify-plan",
            "--workspace",
            "w",
            "--requirement",
            "R1",
            "--requirement",
            "R2",
            "--requirement",
            "R9",
            "--changed",
            "src/lib.rs",
        ],
    )
    .success());
    assert_eq!(p["verification_status"], "not_verified");
    assert_eq!(p["ready_for_review"], false);
    let blockers = p["blockers"].to_string();
    assert!(
        blockers.contains("R9") && blockers.contains("not found"),
        "{blockers}"
    );
    assert!(
        blockers.contains("R2") && blockers.contains("missing"),
        "{blockers}"
    );
    assert!(
        blockers.contains("R1"),
        "R1 has no verification link: {blockers}"
    );
    assert_eq!(p["run_full_suite"], true);
    // with no requirements and no changes the plan still refuses an all-clear
    let p = j(&run(h.path(), &["verify-plan", "--workspace", "w"]).success());
    assert_eq!(p["ready_for_review"], false);
}

#[test]
fn release_gates_pins_and_writes_a_manifest_once() {
    let (h, _src) = indexed();
    let out = h.path().join("manifest.json");
    // untraced requirement blocks the release
    run(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "v1",
            "--require",
            "R2",
        ],
    )
    .failure();
    // no snapshot was created by the failed gate
    assert_eq!(
        j(&run(h.path(), &["snapshot", "list", "--workspace", "w"]).success()),
        Value::Array(vec![])
    );
    let m = j(&run(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "v1",
            "--require",
            "R2",
            "--allow-partial",
            "--out",
            out.to_str().unwrap(),
        ],
    )
    .success());
    assert_eq!(m["verification_status"], "not_verified");
    assert!(!m["blockers_overridden"].as_array().unwrap().is_empty());
    assert!(out.is_file());
    let snaps = j(&run(h.path(), &["snapshot", "list", "--workspace", "w"]).success());
    assert_eq!(snaps[0]["label"], "v1");
    assert_eq!(snaps[0]["pinned"], true);
    // manifest path must not exist; labels are immutable
    run(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "v2",
            "--allow-partial",
            "--out",
            out.to_str().unwrap(),
        ],
    )
    .failure();
    run(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "v1",
            "--allow-partial",
        ],
    )
    .failure();
}
