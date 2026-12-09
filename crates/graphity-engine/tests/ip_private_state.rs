//! IP path "cache/index/state" (repository mode): `graphity init` must create
//! the storage directory owner-only so a co-resident user cannot read the index.

use std::os::unix::fs::PermissionsExt;

use graphity_engine::{init_repository, InitOptions};

#[test]
fn init_creates_owner_only_storage_directory() {
    let tmp = tempfile::TempDir::new().unwrap();
    init_repository(InitOptions {
        repo_root: tmp.path().into(),
    })
    .unwrap();
    let mode = std::fs::metadata(tmp.path().join(".graphity"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
}
