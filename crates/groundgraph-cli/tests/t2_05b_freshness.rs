//! T2.05.B / T2.03.B: stale-index conditions must not be reported as fresh and
//! must force the full-suite fallback in test selection.
use assert_cmd::Command;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command as Proc;

fn git(dir: &Path, args: &[&str]) {
    let o = Proc::new("git")
        .current_dir(dir)
        .args(["-c", "user.email=t@example.invalid", "-c", "user.name=t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn run(home: &Path, args: &[&str]) -> Value {
    let o = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(args)
        .assert()
        .success();
    serde_json::from_slice(&o.get_output().stdout).unwrap_or(Value::Null)
}

const LIB: &str = "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() { assert_eq!(add(1, 2), 3); }\n}\n";

fn home() -> tempfile::TempDir {
    let h = tempfile::tempdir().unwrap();
    std::fs::set_permissions(h.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    h
}

#[test]
fn moved_head_forces_full_suite_fallback_in_test_selection() {
    let h = home();
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), LIB).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "i"]);
    run(h.path(), &["workspace", "create", "w", "--name", "W"]);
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
            root.to_str().unwrap(),
        ],
    );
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
    );
    let before = run(
        h.path(),
        &["intel", "--workspace", "w", "--changed", "src/lib.rs"],
    );
    assert_eq!(
        before["test_selection"]["fallback_full_suite"], false,
        "fixture sanity"
    );
    std::fs::write(root.join("src/other.rs"), "pub fn z() {}\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "second"]);
    let after = run(
        h.path(),
        &["intel", "--workspace", "w", "--changed", "src/lib.rs"],
    );
    assert!(
        after["warnings"]
            .to_string()
            .contains("changed since indexing"),
        "revision change must warn"
    );
    assert_eq!(
        after["test_selection"]["fallback_full_suite"], true,
        "index predates HEAD but test selection claims a safe subset: {}",
        after["test_selection"]
    );
    let plan = run(
        h.path(),
        &["verify-plan", "--workspace", "w", "--changed", "src/lib.rs"],
    );
    assert_eq!(
        plan["run_full_suite"], true,
        "verification plan on a stale revision must require the full suite"
    );
}

#[test]
fn moved_worktree_view_head_is_reported_by_status_events() {
    let h = home();
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let base = root.join("base");
    std::fs::create_dir_all(base.join("src")).unwrap();
    std::fs::write(base.join("src/lib.rs"), LIB).unwrap();
    git(&base, &["init", "-q", "-b", "main"]);
    git(&base, &["add", "."]);
    git(&base, &["commit", "-q", "-m", "i"]);
    let wt = root.join("wt");
    git(
        &base,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            wt.to_str().unwrap(),
        ],
    );
    run(h.path(), &["workspace", "create", "w", "--name", "W"]);
    run(
        h.path(),
        &[
            "source",
            "add",
            "--workspace",
            "w",
            "--name",
            "base",
            "--path",
            base.to_str().unwrap(),
        ],
    );
    run(
        h.path(),
        &[
            "source",
            "add-view",
            "--workspace",
            "w",
            "--base",
            "base",
            "--name",
            "feat",
            "--path",
            wt.to_str().unwrap(),
            "--label",
            "feature",
        ],
    );
    run(
        h.path(),
        &[
            "ingest",
            "--workspace",
            "w",
            "--source",
            "feat",
            "--mode",
            "structural",
        ],
    );
    let e0 = run(h.path(), &["events", "--workspace", "w"]);
    assert_eq!(e0["branch_changed"], false);
    std::fs::write(wt.join("src/new.rs"), "pub fn n() {}\n").unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "wt change"]);
    let e1 = run(h.path(), &["events", "--workspace", "w"]);
    assert_eq!(
        e1["branch_changed"], true,
        "the view's checkout moved to a new commit after indexing but events do not report it: {e1}"
    );
}
