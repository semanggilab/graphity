//! T3.02.A / V20 — filesystem access controls around backup/restore: bundles
//! and restored homes stay owner-only (0700/0600), symlinked destinations are
//! refused, and manifest identity fields cannot traverse.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use graphity_store::backup::{backup_workspace, restore_workspace_backup};
use graphity_store::registry::Registry;
use graphity_store::Store;

fn setup(root: &Path, slug: &str) -> (PathBuf, String) {
    let home = root.join("home");
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace(slug, slug).unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();
    (home, ws.id)
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode()
}

#[test]
fn bundles_and_restored_homes_are_owner_only() {
    let root = tempfile::tempdir().unwrap();
    let (home, ws_id) = setup(root.path(), "perm");
    let bundle = root.path().join("bundle");
    std::fs::create_dir_all(root.path()).unwrap();
    let registry = Registry::open_read_only(home.join("registry.sqlite")).unwrap();
    backup_workspace(&registry, &ws_id, &bundle, None).unwrap();

    assert_eq!(mode(&bundle) & 0o777, 0o700, "bundle dir is 0700");
    assert_eq!(mode(&bundle.join("manifest.json")) & 0o777, 0o600);
    assert_eq!(mode(&bundle.join("registry.sqlite")) & 0o777, 0o600);
    assert_eq!(mode(&bundle.join("graph.sqlite")) & 0o777, 0o600);

    let restored = root.path().join("restored");
    restore_workspace_backup(&bundle, &restored, None).unwrap();
    assert_eq!(mode(&restored) & 0o777, 0o700, "restored home is 0700");
    assert_eq!(mode(&restored.join("registry.sqlite")) & 0o777, 0o600);
    let graph = restored
        .join("workspaces")
        .join(&ws_id)
        .join("graph.sqlite");
    assert_eq!(mode(&graph) & 0o777, 0o600);
}

#[test]
fn restore_refuses_a_symlinked_destination() {
    let root = tempfile::tempdir().unwrap();
    let (home, ws_id) = setup(root.path(), "link");
    let bundle = root.path().join("bundle");
    let registry = Registry::open_read_only(home.join("registry.sqlite")).unwrap();
    backup_workspace(&registry, &ws_id, &bundle, None).unwrap();

    let real_dir = root.path().join("real-dir");
    std::fs::create_dir_all(&real_dir).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real_dir, &link).unwrap();

    assert!(
        restore_workspace_backup(&bundle, &link, None).is_err(),
        "restoring through a symlink destination must fail closed"
    );
    let inside: Vec<_> = std::fs::read_dir(&real_dir).unwrap().collect();
    assert!(inside.is_empty(), "the symlink target must stay untouched");
}

#[test]
fn restore_rejects_a_manifest_whose_workspace_id_would_traverse() {
    let root = tempfile::tempdir().unwrap();
    let (home, ws_id) = setup(root.path(), "trav");
    let bundle = root.path().join("bundle");
    let registry = Registry::open_read_only(home.join("registry.sqlite")).unwrap();
    backup_workspace(&registry, &ws_id, &bundle, None).unwrap();

    // Hand-craft a manifest whose identity field is a traversal path; the
    // structural validation must reject it before any filesystem work.
    let forged = root.path().join("forged-bundle");
    std::fs::create_dir_all(&forged).unwrap();
    for name in ["registry.sqlite", "graph.sqlite"] {
        std::fs::copy(bundle.join(name), forged.join(name)).unwrap();
    }
    std::fs::write(
        forged.join("manifest.json"),
        r#"{"version":1,"workspace_id":"../../evil-ws","registry_sha256":"x","graph_sha256":"y"}"#,
    )
    .unwrap();
    let dest = root.path().join("escape");
    assert!(restore_workspace_backup(&forged, &dest, None).is_err());
    assert!(!dest.exists(), "a forged manifest must not create a home");
}
