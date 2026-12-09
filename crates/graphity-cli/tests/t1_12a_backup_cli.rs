use assert_cmd::Command;
use graphity_store::{registry::Registry, Store};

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
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .arg("backup")
        .args(["--workspace", "pilot"])
        .arg(&bundle)
        .assert()
        .success();
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .arg("restore")
        .arg(&bundle)
        .arg(&restore)
        .assert()
        .success();
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .arg("restore")
        .arg(&bundle)
        .arg(&restore)
        .assert()
        .failure();
    let result = Registry::open_read_only(restore.join("registry.sqlite")).unwrap();
    assert_eq!(result.resolve_workspace("pilot").unwrap().id, ws.id);
    assert!(!root.path().join(".graphity").exists());
}

#[test]
fn cli_backup_passphrase_env_encrypts_and_restore_requires_it() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("pilot", "Pilot").unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();
    let bundle = root.path().join("bundle");
    let restore = root.path().join("restore");

    // Missing environment variable must fail before any bundle is written.
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .env_remove("GRAPHITY_BACKUP_PASSPHRASE")
        .arg("backup")
        .args([
            "--workspace",
            "pilot",
            "--passphrase-env",
            "GRAPHITY_BACKUP_PASSPHRASE",
        ])
        .arg(&bundle)
        .assert()
        .failure();
    assert!(!bundle.exists());

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .env("GRAPHITY_BACKUP_PASSPHRASE", "staple horse correct battery")
        .arg("backup")
        .args([
            "--workspace",
            "pilot",
            "--passphrase-env",
            "GRAPHITY_BACKUP_PASSPHRASE",
        ])
        .arg(&bundle)
        .assert()
        .success();
    assert!(bundle.join("graph.sqlite.age").is_file());
    assert!(
        !bundle.join("graph.sqlite").exists(),
        "no plaintext at rest"
    );

    // Restoring without the passphrase fails; with it the workspace returns.
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .arg("restore")
        .arg(&bundle)
        .arg(&restore)
        .assert()
        .failure();
    assert!(!restore.exists());
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_BACKUP_PASSPHRASE", "staple horse correct battery")
        .arg("restore")
        .args(["--passphrase-env", "GRAPHITY_BACKUP_PASSPHRASE"])
        .arg(&bundle)
        .arg(&restore)
        .assert()
        .success();
    let result = Registry::open_read_only(restore.join("registry.sqlite")).unwrap();
    assert!(result.resolve_workspace("pilot").is_ok());
}
