use assert_cmd::Command;
use groundgraph_store::{registry::Registry, Store};

#[test]
fn cli_backup_and_restore_are_scoped_and_do_not_overwrite() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("pilot", "Pilot").unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();
    let bundle = root.path().join("bundle");
    let restore = root.path().join("restore");
    Command::cargo_bin("groundgraph")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .arg("backup")
        .args(["--workspace", "pilot"])
        .arg(&bundle)
        .assert()
        .success();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .current_dir(root.path())
        .arg("restore")
        .arg(&bundle)
        .arg(&restore)
        .assert()
        .success();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .current_dir(root.path())
        .arg("restore")
        .arg(&bundle)
        .arg(&restore)
        .assert()
        .failure();
    let result = Registry::open_read_only(restore.join("registry.sqlite")).unwrap();
    assert_eq!(result.resolve_workspace("pilot").unwrap().id, ws.id);
    assert!(!root.path().join(".groundgraph").exists());
}
