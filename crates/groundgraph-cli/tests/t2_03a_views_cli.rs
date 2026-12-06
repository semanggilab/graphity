//! T2.03.A (R15/V15): branch/worktree revision views are isolated, queryable on
//! their own, excluded from default scope, switchable and removable.
//! Synthetic fixtures only; real `git worktree` is used when git is present.

use assert_cmd::Command;
use serde_json::Value;
use std::path::Path;
use std::process::Command as Proc;

fn git(dir: &Path, args: &[&str]) -> bool {
    Proc::new("git")
        .current_dir(dir)
        .args(["-c", "user.email=t@example.invalid", "-c", "user.name=t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn cli(home: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(args)
        .assert()
}

fn json(a: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&a.get_output().stdout).unwrap()
}

fn hits(home: &Path, extra: &[&str], q: &str) -> Vec<String> {
    let mut args = vec!["query", "--workspace", "w"];
    args.extend_from_slice(extra);
    args.push(q);
    let a = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(&args)
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&a.stdout).unwrap_or(Value::Null);
    v["results"]
        .as_array()
        .map(|r| {
            r.iter()
                .map(|x| x["source_id"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

struct Fx {
    home: tempfile::TempDir,
    _base_dir: tempfile::TempDir,
    _wt_dir: tempfile::TempDir,
    base: std::path::PathBuf,
    wt: std::path::PathBuf,
    real_worktree: bool,
}

fn fixture() -> Fx {
    let home = tempfile::tempdir().unwrap();
    let base_dir = tempfile::tempdir().unwrap();
    let wt_dir = tempfile::tempdir().unwrap();
    let base = base_dir.path().canonicalize().unwrap();
    let wt = wt_dir.path().canonicalize().unwrap().join("feature");
    std::fs::write(
        base.join("backoff.md"),
        "# Backoff\n\nlegacy_backoff doubles the delay every attempt.\n",
    )
    .unwrap();
    let mut real = git(&base, &["init", "-q", "-b", "main"])
        && git(&base, &["add", "."])
        && git(&base, &["commit", "-q", "-m", "init"])
        && git(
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
    if real {
        std::fs::write(
            wt.join("backoff.md"),
            "# Backoff\n\nmodern_backoff uses jittered exponential delay.\n",
        )
        .unwrap();
    } else {
        // git unavailable: plain checkout copy (kind=checkout)
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(
            wt.join("backoff.md"),
            "# Backoff\n\nmodern_backoff uses jittered exponential delay.\n",
        )
        .unwrap();
        real = false;
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    cli(home.path(), &["workspace", "create", "w", "--name", "W"]).success();
    Fx {
        home,
        _base_dir: base_dir,
        _wt_dir: wt_dir,
        base,
        wt,
        real_worktree: real,
    }
}

fn setup(fx: &Fx) -> (String, String) {
    let h = fx.home.path();
    let b = cli(
        h,
        &[
            "source",
            "add",
            "--workspace",
            "w",
            "--name",
            "base",
            "--path",
            fx.base.to_str().unwrap(),
        ],
    )
    .success();
    let base_id = String::from_utf8(b.get_output().stdout.clone())
        .unwrap()
        .trim()
        .to_string();
    let v = cli(
        h,
        &[
            "source",
            "add-view",
            "--workspace",
            "w",
            "--base",
            "base",
            "--name",
            "feature",
            "--path",
            fx.wt.to_str().unwrap(),
            "--label",
            "feature",
        ],
    )
    .success();
    let view = json(&v);
    for s in ["base", "feature"] {
        cli(
            h,
            &[
                "ingest",
                "--workspace",
                "w",
                "--source",
                s,
                "--mode",
                "structural",
            ],
        )
        .success();
    }
    (base_id, view["source_id"].as_str().unwrap().to_string())
}

#[test]
fn two_worktrees_with_conflicting_content_answer_independently() {
    let fx = fixture();
    let (base_id, view_id) = setup(&fx);
    let h = fx.home.path();
    // default scope: only the base, never the view
    assert_eq!(hits(h, &[], "legacy_backoff"), vec![base_id.clone()]);
    assert!(
        hits(h, &[], "modern_backoff").is_empty(),
        "view must not leak into default scope"
    );
    // selecting the view isolates it
    assert_eq!(
        hits(h, &["--source", "feature"], "modern_backoff"),
        vec![view_id.clone()]
    );
    assert!(hits(h, &["--source", "feature"], "legacy_backoff").is_empty());
    // selecting the base excludes the view
    assert!(hits(h, &["--source", "base"], "modern_backoff").is_empty());
    let views = json(&cli(h, &["source", "views", "--workspace", "w"]).success());
    assert_eq!(views[0]["source_id"], view_id.as_str());
    assert_eq!(views[0]["base_source_id"], base_id.as_str());
    assert_eq!(
        views[0]["kind"],
        if fx.real_worktree {
            "git-worktree"
        } else {
            "checkout"
        }
    );
}

#[test]
fn switching_a_view_reconciles_adds_changes_and_deletes() {
    let fx = fixture();
    let (_base, view_id) = setup(&fx);
    let h = fx.home.path();
    std::fs::remove_file(fx.wt.join("backoff.md")).unwrap();
    std::fs::write(
        fx.wt.join("other.md"),
        "# Other\n\nsolstice_marker is new.\n",
    )
    .unwrap();
    let s = json(
        &cli(
            h,
            &[
                "source",
                "switch-view",
                "--workspace",
                "w",
                "--view",
                "feature",
                "--label",
                "release/2",
            ],
        )
        .success(),
    );
    assert_eq!(s["label"], "release/2");
    cli(
        h,
        &[
            "ingest",
            "--workspace",
            "w",
            "--source",
            "feature",
            "--mode",
            "structural",
        ],
    )
    .success();
    assert!(
        hits(h, &["--source", "feature"], "modern_backoff").is_empty(),
        "deleted file must be gone"
    );
    assert_eq!(
        hits(h, &["--source", "feature"], "solstice_marker"),
        vec![view_id]
    );
    // the base was untouched
    assert!(!hits(h, &[], "legacy_backoff").is_empty());
}

#[test]
fn removing_a_view_purges_only_that_view() {
    let fx = fixture();
    let (base_id, _view) = setup(&fx);
    let h = fx.home.path();
    // confirmation is required
    cli(
        h,
        &[
            "source",
            "remove-view",
            "--workspace",
            "w",
            "--view",
            "feature",
        ],
    )
    .failure();
    assert_eq!(hits(h, &["--source", "feature"], "modern_backoff").len(), 1);
    // a base cannot be removed through remove-view
    cli(
        h,
        &[
            "source",
            "remove-view",
            "--workspace",
            "w",
            "--view",
            "base",
            "--yes",
        ],
    )
    .failure();
    cli(
        h,
        &[
            "source",
            "remove-view",
            "--workspace",
            "w",
            "--view",
            "feature",
            "--yes",
        ],
    )
    .success();
    cli(
        h,
        &[
            "query",
            "--workspace",
            "w",
            "--source",
            "feature",
            "modern_backoff",
        ],
    )
    .failure();
    assert_eq!(hits(h, &[], "legacy_backoff"), vec![base_id]);
    assert!(fx.wt.join("backoff.md").exists(), "files are never touched");
    assert_eq!(
        json(&cli(h, &["source", "views", "--workspace", "w"]).success()),
        Value::Array(vec![])
    );
}

#[test]
fn a_view_of_a_view_and_foreign_worktrees_are_rejected() {
    let fx = fixture();
    setup(&fx);
    let h = fx.home.path();
    let other = tempfile::tempdir().unwrap();
    cli(
        h,
        &[
            "source",
            "add-view",
            "--workspace",
            "w",
            "--base",
            "feature",
            "--name",
            "v2",
            "--path",
            other.path().to_str().unwrap(),
            "--label",
            "x",
        ],
    )
    .failure();
    cli(
        h,
        &[
            "source",
            "add-view",
            "--workspace",
            "w",
            "--base",
            "base",
            "--name",
            "v3",
            "--path",
            other.path().to_str().unwrap(),
            "--label",
            "bad\nlabel",
        ],
    )
    .failure();
    // a forged `.git` file pointing at a foreign gitdir is not a worktree of the base
    let forged = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    std::fs::write(
        forged.path().join(".git"),
        format!("gitdir: {}\n", foreign.path().display()),
    )
    .unwrap();
    cli(
        h,
        &[
            "source",
            "add-view",
            "--workspace",
            "w",
            "--base",
            "base",
            "--name",
            "v4",
            "--path",
            forged.path().to_str().unwrap(),
            "--label",
            "x",
        ],
    )
    .failure();
    // a base with dependent views cannot be unregistered through the registry
    // (checked at the library level in the store tests)
}
