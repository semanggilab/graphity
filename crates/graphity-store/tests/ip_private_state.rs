//! IP path "cache/index/state": indexed graph state must be owner-only on disk
//! (DB, WAL/SHM sidecars, single-writer lock, newly created directories), so a
//! co-resident local user cannot copy the index. Existing, looser files are
//! tightened on open.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use graphity_store::Store;

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn new_database_and_created_directories_are_owner_only() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("a/b/graph.sqlite");
    let mut store = Store::open(&db).unwrap();
    store.migrate().unwrap();
    assert_eq!(mode(&db), 0o600);
    assert_eq!(mode(&tmp.path().join("a")), 0o700);
    assert_eq!(mode(&tmp.path().join("a/b")), 0o700);
    // WAL/SHM sidecars inherit the main file's mode; assert it, do not assume.
    for suffix in ["-wal", "-shm"] {
        let side = db.with_file_name(format!("graph.sqlite{suffix}"));
        if side.exists() {
            assert_eq!(mode(&side), 0o600, "{suffix}");
        }
    }
}

#[test]
fn existing_world_readable_database_is_tightened_on_open() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("graph.db");
    drop(Store::open(&db).unwrap());
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(Store::open(&db).unwrap());
    assert_eq!(mode(&db), 0o600);
}

#[test]
fn existing_directories_are_not_chmodded() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("shared");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    drop(Store::open(dir.join("graph.db")).unwrap());
    assert_eq!(
        mode(&dir),
        0o755,
        "pre-existing user directories stay as-is"
    );
}

#[test]
fn writer_lock_file_is_owner_only() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("ws/graph.sqlite");
    let _lock = graphity_store::WriterLock::try_acquire(&db).unwrap();
    assert_eq!(mode(&tmp.path().join("ws/graph.sqlite.writer.lock")), 0o600);
    assert_eq!(mode(&tmp.path().join("ws")), 0o700);
}
