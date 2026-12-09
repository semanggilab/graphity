use graphity_store::{
    backup::{apply_backup_retention, backup_workspace, restore_workspace_backup},
    registry::Registry,
    Store,
};

const PASSPHRASE: &str = "correct horse battery staple";

fn seeded_workspace(home: &std::path::Path) -> Registry {
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("one", "One").unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();
    let writer = rusqlite::Connection::open(registry.workspace_db_path(&ws)).unwrap();
    writer
        .execute_batch("UPDATE graph_state SET generation=42 WHERE id=1;")
        .unwrap();
    registry
}

#[test]
fn encrypted_backup_roundtrip_restores_a_verified_workspace() {
    let home = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let registry = seeded_workspace(home.path());
    let ws_id = registry.resolve_workspace("one").unwrap().id;

    let bundle = backups.path().join("bundle");
    backup_workspace(&registry, "one", &bundle, Some(PASSPHRASE)).unwrap();

    // No plaintext database may remain in the bundle.
    assert!(!bundle.join("registry.sqlite").exists());
    assert!(!bundle.join("graph.sqlite").exists());
    assert!(bundle.join("registry.sqlite.age").is_file());
    assert!(bundle.join("graph.sqlite.age").is_file());

    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(bundle.join("manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["version"], 2, "encrypted bundles are manifest v2");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&bundle).unwrap().permissions().mode() & 0o777,
            0o700,
            "bundle directory must stay owner-only"
        );
        for name in ["registry.sqlite.age", "graph.sqlite.age", "manifest.json"] {
            assert_eq!(
                std::fs::metadata(bundle.join(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "{name} must be owner-only"
            );
        }
    }

    let restored = backups.path().join("restored");
    restore_workspace_backup(&bundle, &restored, Some(PASSPHRASE)).unwrap();
    let copy = Registry::open_read_only(restored.join("registry.sqlite")).unwrap();
    assert_eq!(copy.resolve_workspace("one").unwrap().id, ws_id);
    let ws = copy.resolve_workspace("one").unwrap();
    let generation: i64 = rusqlite::Connection::open(copy.workspace_db_path_checked(&ws).unwrap())
        .unwrap()
        .query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(generation, 42, "snapshot contents must survive encryption");
}

#[test]
fn encrypted_backup_rejects_a_wrong_passphrase_and_creates_no_destination() {
    let home = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let registry = seeded_workspace(home.path());

    let bundle = backups.path().join("bundle");
    backup_workspace(&registry, "one", &bundle, Some(PASSPHRASE)).unwrap();

    let restored = backups.path().join("restored");
    let err = restore_workspace_backup(&bundle, &restored, Some("wrong passphrase"))
        .expect_err("wrong passphrase must fail");
    assert!(
        err.to_string().to_lowercase().contains("decrypt")
            || err.to_string().to_lowercase().contains("passphrase"),
        "error should explain the decryption failure: {err}"
    );
    assert!(
        !restored.exists(),
        "a failed restore must leave no destination behind"
    );
}

#[test]
fn restore_requires_passphrase_for_encrypted_and_rejects_one_for_plain() {
    let home = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let registry = seeded_workspace(home.path());

    let encrypted = backups.path().join("encrypted");
    backup_workspace(&registry, "one", &encrypted, Some(PASSPHRASE)).unwrap();
    let plain = backups.path().join("plain");
    backup_workspace(&registry, "one", &plain, None).unwrap();

    let err = restore_workspace_backup(&encrypted, &backups.path().join("r1"), None)
        .expect_err("encrypted bundle without a passphrase must fail");
    assert!(
        err.to_string().to_lowercase().contains("passphrase"),
        "error should point at the missing passphrase: {err}"
    );
    assert!(!backups.path().join("r1").exists());

    let err = restore_workspace_backup(&plain, &backups.path().join("r2"), Some(PASSPHRASE))
        .expect_err("plain bundle with a passphrase must fail");
    assert!(
        err.to_string().to_lowercase().contains("not encrypted"),
        "error should explain the bundle is not encrypted: {err}"
    );
    assert!(!backups.path().join("r2").exists());

    // The plain v1 path keeps working unchanged.
    restore_workspace_backup(&plain, &backups.path().join("r3"), None).unwrap();
    assert!(backups.path().join("r3").exists());
}

#[test]
fn retention_counts_encrypted_bundles() {
    let home = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let registry = seeded_workspace(home.path());
    let ws_id = registry.resolve_workspace("one").unwrap().id;

    let b1 = backups.path().join("b1");
    let b2 = backups.path().join("b2");
    let b3 = backups.path().join("b3");
    backup_workspace(&registry, "one", &b1, Some(PASSPHRASE)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    backup_workspace(&registry, "one", &b2, Some(PASSPHRASE)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    backup_workspace(&registry, "one", &b3, Some(PASSPHRASE)).unwrap();

    let removed = apply_backup_retention(backups.path(), &ws_id, 2).unwrap();
    assert_eq!(
        removed,
        vec![b1.clone()],
        "oldest encrypted bundle is removed"
    );
    assert!(!b1.exists());
    assert!(b2.join("graph.sqlite.age").is_file());
    assert!(b3.join("graph.sqlite.age").is_file());
}
