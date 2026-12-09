use graphity_store::{
    backup::{backup_workspace, restore_workspace_backup},
    registry::{Registry, SourceKind},
    Store,
};

#[test]
fn backup_restores_one_workspace_and_refuses_tampering_and_overwrite() {
    let home = tempfile::tempdir().unwrap();
    let source_dir = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(home.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("one", "One").unwrap();
    registry.create_workspace("other", "Other").unwrap();
    registry
        .add_source(
            &ws.id,
            None,
            "docs",
            source_dir.path(),
            SourceKind::Documentation,
        )
        .unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();
    let writer = rusqlite::Connection::open(registry.workspace_db_path(&ws)).unwrap();
    writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; UPDATE graph_state SET generation=42 WHERE id=1;").unwrap();
    let bundle = backups.path().join("bundle");
    backup_workspace(&registry, "one", &bundle, None).unwrap();
    assert!(backup_workspace(&registry, "one", &bundle, None).is_err());
    let restored = backups.path().join("restored");
    restore_workspace_backup(&bundle, &restored, None).unwrap();
    let copy = Registry::open_read_only(restored.join("registry.sqlite")).unwrap();
    assert_eq!(copy.list_workspaces().unwrap().len(), 1);
    assert_eq!(copy.resolve_workspace("one").unwrap().id, ws.id);
    assert!(copy.resolve_workspace("other").is_err());
    assert_eq!(copy.list_sources(&ws.id, None).unwrap().len(), 1);
    let restored_graph = copy.workspace_db_path_checked(&ws).unwrap();
    assert!(restored_graph.is_file());
    let restored_db = rusqlite::Connection::open(restored_graph).unwrap();
    let generation: i64 = restored_db
        .query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        generation, 42,
        "snapshot must include committed WAL contents"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&bundle).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(bundle.join("graph.sqlite"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&restored).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    assert!(restore_workspace_backup(&bundle, &restored, None).is_err());
    std::fs::write(bundle.join("graph.sqlite-wal"), b"unexpected").unwrap();
    assert!(restore_workspace_backup(&bundle, &backups.path().join("sidecar"), None).is_err());
    std::fs::remove_file(bundle.join("graph.sqlite-wal")).unwrap();
    {
        use sha2::{Digest, Sha256};
        let graph_path = bundle.join("graph.sqlite");
        let db = rusqlite::Connection::open(&graph_path).unwrap();
        db.execute_batch("DROP TABLE claim_review;").unwrap();
        drop(db);
        let manifest_path = bundle.join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        manifest["graph_sha256"] =
            format!("{:x}", Sha256::digest(std::fs::read(&graph_path).unwrap())).into();
        std::fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(
            restore_workspace_backup(&bundle, &backups.path().join("bad-schema"), None).is_err()
        );
    }
    std::fs::write(bundle.join("graph.sqlite"), b"corrupted").unwrap();
    let invalid = backups.path().join("invalid");
    assert!(restore_workspace_backup(&bundle, &invalid, None).is_err());
    assert!(!invalid.exists());
}

#[test]
fn crash_child() {
    let Some(db) = std::env::var_os("GRAPHITY_CRASH_TEST_DB") else {
        return;
    };
    let marker = std::env::var_os("GRAPHITY_CRASH_TEST_MARKER").unwrap();
    let connection = rusqlite::Connection::open(db).unwrap();
    connection
        .execute_batch("BEGIN IMMEDIATE; UPDATE graph_state SET generation=99 WHERE id=1;")
        .unwrap();
    if std::env::var_os("GRAPHITY_CRASH_TEST_COMMIT").is_some() {
        connection.execute_batch("COMMIT").unwrap();
    }
    std::fs::write(marker, b"ready").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(30));
}

#[test]
fn killed_uncommitted_writer_is_rolled_back_before_backup() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("crash", "Crash").unwrap();
    let path = registry.workspace_db_path(&ws);
    let mut store = Store::open(&path).unwrap();
    store.migrate().unwrap();
    drop(store);
    let marker = root.path().join("ready");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child", "--nocapture"])
        .env("GRAPHITY_CRASH_TEST_DB", &path)
        .env("GRAPHITY_CRASH_TEST_MARKER", &marker)
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while !marker.exists() && started.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !marker.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("writer did not start");
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let generation: i64 = db
        .query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(generation, 0);
    backup_workspace(&registry, "crash", &root.path().join("after-crash"), None).unwrap();
}

#[test]
fn killed_committed_writer_preserves_committed_generation() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("after", "After").unwrap();
    let path = registry.workspace_db_path(&ws);
    let mut store = Store::open(&path).unwrap();
    store.migrate().unwrap();
    drop(store);
    let marker = root.path().join("ready");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child", "--nocapture"])
        .env("GRAPHITY_CRASH_TEST_DB", &path)
        .env("GRAPHITY_CRASH_TEST_MARKER", &marker)
        .env("GRAPHITY_CRASH_TEST_COMMIT", "1")
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while !marker.exists() && started.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !marker.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("writer did not commit");
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let generation: i64 = db
        .query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(generation, 99);
    let bundle = root.path().join("after-crash");
    backup_workspace(&registry, "after", &bundle, None).unwrap();
    let saved = rusqlite::Connection::open(bundle.join("graph.sqlite")).unwrap();
    let saved_generation: i64 = saved
        .query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(saved_generation, 99);
}

#[test]
fn previous_schema_can_be_backed_up_restored_and_migrated() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("old", "Old").unwrap();
    let path = registry.workspace_db_path(&ws);
    let mut store = Store::open(&path).unwrap();
    store.migrate().unwrap();
    drop(store);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE source_revision; DROP TABLE snapshot_entry; DROP TABLE snapshot_blob; DROP TABLE snapshot; DELETE FROM schema_version WHERE version >= 11;")
        .unwrap();
    drop(db);
    let bundle = root.path().join("previous");
    backup_workspace(&registry, "old", &bundle, None).unwrap();
    let restored = root.path().join("restored-previous");
    restore_workspace_backup(&bundle, &restored, None).unwrap();
    let restored_registry = Registry::open_read_only(restored.join("registry.sqlite")).unwrap();
    let mut upgraded = Store::open(restored_registry.workspace_db_path(&ws)).unwrap();
    upgraded.migrate().unwrap();
    drop(upgraded);
    let db = rusqlite::Connection::open(restored_registry.workspace_db_path(&ws)).unwrap();
    let version: i64 = db
        .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        version, 14,
        "the restored old schema must migrate to the current version (update when migrations append)"
    );
    let original = rusqlite::Connection::open(path).unwrap();
    let original_version: i64 = original
        .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        original_version, 10,
        "restore and upgrade must not mutate the original"
    );
}
