//! T2.03.B: a worktree view nested inside its base root must not leak into the
//! base source's default-scope graph.
use assert_cmd::Command;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn cli(home: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(args)
        .assert()
}

fn query_sources(home: &Path, q: &str) -> Vec<(String, String)> {
    let out = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(["query", "--workspace", "w", q])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    v["results"]
        .as_array()
        .map(|r| {
            r.iter()
                .map(|x| {
                    (
                        x["source_id"].as_str().unwrap_or("").to_string(),
                        x["path"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn view_nested_in_base_root_does_not_contaminate_default_scope() {
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let base_dir = tempfile::tempdir().unwrap();
    let base = base_dir.path().canonicalize().unwrap();
    std::fs::write(base.join("doc.md"), "# Doc\n\nlegacyzeta behaviour.\n").unwrap();
    // a (non-hidden) checkout of another revision living inside the base root
    let view = base.join("checkouts").join("feature");
    std::fs::create_dir_all(&view).unwrap();
    std::fs::write(view.join("doc.md"), "# Doc\n\nmodernzeta behaviour.\n").unwrap();

    cli(home.path(), &["workspace", "create", "w", "--name", "W"]).success();
    cli(
        home.path(),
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
    )
    .success();
    cli(
        home.path(),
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
            view.to_str().unwrap(),
            "--label",
            "feature",
        ],
    )
    .success();
    for s in ["base", "feature"] {
        cli(
            home.path(),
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
    // default scope excludes the view: the view-only token must not be answerable
    let hits = query_sources(home.path(), "modernzeta");
    assert!(
        hits.is_empty(),
        "view-only content leaked into default scope through the base source: {hits:?}"
    );
}
