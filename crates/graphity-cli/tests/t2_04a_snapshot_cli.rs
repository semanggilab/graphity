//! T2.04.A CLI: historical query and diff match snapshots; GC retains referenced data.
use assert_cmd::Command;
use serde_json::Value;
use std::path::Path;

fn cli(home: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(args)
        .assert()
}
fn j(a: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&a.get_output().stdout).unwrap()
}

#[test]
fn snapshot_lifecycle_query_diff_gc() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let src = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::write(src.path().join("a.md"), "# Alpha\n\nquasar original text\n").unwrap();
    cli(h, &["workspace", "create", "w", "--name", "W"]).success();
    cli(
        h,
        &[
            "source",
            "add",
            "--workspace",
            "w",
            "--name",
            "docs",
            "--path",
            src.path().to_str().unwrap(),
        ],
    )
    .success();
    let ing = || {
        cli(
            h,
            &[
                "ingest",
                "--workspace",
                "w",
                "--source",
                "docs",
                "--mode",
                "structural",
            ],
        )
        .success()
    };
    ing();
    let s1 = j(&cli(
        h,
        &[
            "snapshot",
            "create",
            "--workspace",
            "w",
            "--source",
            "docs",
            "--label",
            "v1",
        ],
    )
    .success());
    assert_eq!(s1["partial"], false);
    std::fs::write(
        src.path().join("a.md"),
        "# Alpha\n\nnebula rewritten text\n",
    )
    .unwrap();
    std::fs::write(src.path().join("n.md"), "# New\n\nadded later\n").unwrap();
    ing();
    cli(
        h,
        &[
            "snapshot",
            "create",
            "--workspace",
            "w",
            "--source",
            "docs",
            "--label",
            "v2",
        ],
    )
    .success();
    cli(
        h,
        &[
            "snapshot",
            "create",
            "--workspace",
            "w",
            "--source",
            "docs",
            "--label",
            "v2",
        ],
    )
    .failure();
    // historical query matches the snapshot, live query matches the present
    let old = j(&cli(
        h,
        &[
            "snapshot",
            "query",
            "--workspace",
            "w",
            "--snapshot",
            "v1",
            "quasar",
        ],
    )
    .success());
    assert_eq!(old["label"], "v1");
    assert!(!old["results"].as_array().unwrap().is_empty());
    assert!(old["warnings"][0].as_str().unwrap().contains("historical"));
    let gone = j(&cli(
        h,
        &[
            "snapshot",
            "query",
            "--workspace",
            "w",
            "--snapshot",
            "v1",
            "nebula",
        ],
    )
    .success());
    assert!(gone["results"].as_array().unwrap().is_empty());
    let now = j(&cli(
        h,
        &[
            "snapshot",
            "query",
            "--workspace",
            "w",
            "--snapshot",
            "v2",
            "nebula",
        ],
    )
    .success());
    assert!(!now["results"].as_array().unwrap().is_empty());
    let d = j(&cli(h, &["snapshot", "diff", "--workspace", "w", "v1", "v2"]).success());
    assert_eq!(d["files_added"], serde_json::json!(["n.md"]));
    assert_eq!(d["files_changed"], serde_json::json!(["a.md"]));
    // destructive actions need --yes; pinned snapshots survive gc
    cli(
        h,
        &["snapshot", "gc", "--workspace", "w", "--keep-last", "1"],
    )
    .failure();
    cli(h, &["snapshot", "pin", "--workspace", "w", "v1"]).success();
    let g = j(&cli(
        h,
        &[
            "snapshot",
            "gc",
            "--workspace",
            "w",
            "--keep-last",
            "1",
            "--yes",
        ],
    )
    .success());
    assert_eq!(g["snapshots_deleted"], 0);
    cli(
        h,
        &["snapshot", "delete", "--workspace", "w", "v1", "--yes"],
    )
    .failure();
    cli(h, &["snapshot", "unpin", "--workspace", "w", "v1"]).success();
    let g = j(&cli(
        h,
        &[
            "snapshot",
            "gc",
            "--workspace",
            "w",
            "--keep-last",
            "1",
            "--yes",
        ],
    )
    .success());
    assert_eq!(g["snapshots_deleted"], 1);
    cli(
        h,
        &[
            "snapshot",
            "query",
            "--workspace",
            "w",
            "--snapshot",
            "v1",
            "quasar",
        ],
    )
    .failure();
    assert_eq!(
        j(&cli(h, &["snapshot", "list", "--workspace", "w"]).success())
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // an unknown workspace fails closed
    cli(h, &["snapshot", "list", "--workspace", "nope"]).failure();
}
