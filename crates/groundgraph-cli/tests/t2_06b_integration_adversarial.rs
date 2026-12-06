//! T2.06.B independent adversarial checks: onboarding, release gate, plan.
use assert_cmd::Command;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn home() -> tempfile::TempDir {
    let h = tempfile::tempdir().unwrap();
    std::fs::set_permissions(h.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    h
}
fn cli(h: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", h)
        .args(args)
        .assert()
}
fn out(a: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&a.get_output().stdout).unwrap_or(Value::Null)
}
fn tree(root: &Path) -> Vec<String> {
    let mut v = Vec::new();
    let mut st = vec![root.to_path_buf()];
    while let Some(d) = st.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            v.push(format!("{}:{}", e.path().display(), m.len()));
            if m.is_dir() {
                st.push(e.path());
            }
        }
    }
    v.sort();
    v
}

#[test]
fn onboarding_never_suggests_a_symlinked_submodule_that_escapes_the_root() {
    let h = home();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.md"), "# outside\n").unwrap();
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "# A\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("evil")).unwrap();
    std::fs::write(
        root.join(".gitmodules"),
        "[submodule \"x\"]\n\tpath = evil\n\turl = x\n",
    )
    .unwrap();
    let before = tree(&root);
    let o = out(&cli(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "w",
            "--path",
            root.to_str().unwrap(),
            "--name",
            "r",
        ],
    )
    .success());
    assert_eq!(
        before,
        tree(&root),
        "onboarding plan must not write into the repo"
    );
    let paths: Vec<String> = o["plan"]["suggested_sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["path"].as_str().unwrap().to_string())
        .collect();
    assert!(
        paths.iter().all(|p| !p.contains("evil")),
        "symlinked .gitmodules path escaping the root was suggested for registration: {paths:?}"
    );
}

#[test]
fn onboarding_apply_registers_but_never_writes_into_the_repository() {
    let h = home();
    cli(h.path(), &["workspace", "create", "w", "--name", "W"]).success();
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(root.join("README.md"), "# r\n").unwrap();
    let before = tree(&root);
    cli(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "w",
            "--path",
            root.to_str().unwrap(),
            "--name",
            "r",
            "--apply",
        ],
    )
    .success();
    assert_eq!(before, tree(&root));
    // unknown workspace fails closed and registers nothing
    cli(
        h.path(),
        &[
            "onboard",
            "--workspace",
            "nope",
            "--path",
            root.to_str().unwrap(),
            "--name",
            "r",
            "--apply",
        ],
    )
    .failure();
}

fn indexed_repo(h: &Path) -> tempfile::TempDir {
    cli(h, &["workspace", "create", "w", "--name", "W"]).success();
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("REQ.md"), "# R1 Login\n\nNo links.\n").unwrap();
    cli(
        h,
        &[
            "source",
            "add",
            "--workspace",
            "w",
            "--name",
            "repo",
            "--path",
            d.path().to_str().unwrap(),
        ],
    )
    .success();
    cli(
        h,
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
    d
}

#[test]
fn release_gate_blocks_untraced_requirement_and_unknown_requirement() {
    let h = home();
    let _d = indexed_repo(h.path());
    let e = cli(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "r1",
            "--require",
            "R1",
        ],
    )
    .failure();
    assert!(String::from_utf8_lossy(&e.get_output().stderr).contains("blocked"));
    cli(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "r2",
            "--require",
            "R999",
        ],
    )
    .failure();
    // no snapshot may have been created by a blocked release
    let l = out(&cli(h.path(), &["snapshot", "list", "--workspace", "w"]).success());
    assert_eq!(
        l.as_array().unwrap().len(),
        0,
        "blocked release left a snapshot behind"
    );
    // an override is recorded in the manifest and verification stays not_verified
    let m = out(&cli(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "r3",
            "--require",
            "R1",
            "--allow-partial",
        ],
    )
    .success());
    assert_eq!(m["verification_status"], "not_verified");
    assert!(!m["blockers_overridden"].as_array().unwrap().is_empty());
}

#[test]
fn release_without_required_ids_does_not_pass_a_gate_that_checked_nothing() {
    let h = home();
    let _d = indexed_repo(h.path());
    // traceability shows 1 requirement with nothing traced; an empty --require
    // list must not produce a clean "released" manifest without any override.
    let a = cli(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "r0",
        ],
    );
    let o = a.get_output();
    if o.status.success() {
        let m: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert!(
            m["blockers_overridden"].as_array().unwrap().is_empty()
                && m["traceability"]["traced"] == 0
                && m["traceability"]["total"] == 1,
            "unexpected manifest"
        );
        panic!("release gate passed with 0 of 1 requirements traced because no --require was given (gate checked nothing)");
    }
}

#[test]
fn failed_manifest_write_must_not_leave_a_pinned_release_snapshot() {
    let h = home();
    let _d = indexed_repo(h.path());
    let existing = h.path().join("manifest.json");
    std::fs::write(&existing, "x").unwrap();
    cli(
        h.path(),
        &[
            "release",
            "--workspace",
            "w",
            "--source",
            "repo",
            "--label",
            "r1",
            "--allow-partial",
            "--out",
            existing.to_str().unwrap(),
        ],
    )
    .failure();
    let l = out(&cli(h.path(), &["snapshot", "list", "--workspace", "w"]).success());
    assert_eq!(
        l.as_array().unwrap().len(),
        0,
        "release failed on --out but a pinned snapshot was already created: {l}"
    );
}

#[test]
fn view_of_unknown_or_foreign_workspace_and_hostile_ids_fail_closed() {
    let h = home();
    let _d = indexed_repo(h.path());
    cli(
        h.path(),
        &["verify-plan", "--workspace", "w", "--requirement", ""],
    )
    .failure();
    let long = "R".repeat(65);
    cli(
        h.path(),
        &["verify-plan", "--workspace", "w", "--requirement", &long],
    )
    .failure();
    let p = out(&cli(
        h.path(),
        &["verify-plan", "--workspace", "w", "--requirement", "R404"],
    )
    .success());
    assert_eq!(p["verification_status"], "not_verified");
    assert_eq!(p["ready_for_review"], false);
    assert_eq!(p["run_full_suite"], true);
    cli(h.path(), &["events", "--workspace", "missing"]).failure();
    // snapshot delete / gc need confirmation
    cli(h.path(), &["snapshot", "gc", "--workspace", "w"]).failure();
    cli(h.path(), &["snapshot", "delete", "--workspace", "w", "x"]).failure();
}
