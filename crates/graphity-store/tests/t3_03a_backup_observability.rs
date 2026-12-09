//! T3.03.A / V21 — backup retention, audit events and restore drill (store
//! level).

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use graphity_store::backup::{apply_backup_retention, backup_workspace, restore_workspace_backup};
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

fn backup(home: &Path, ws_id: &str, dest: &Path) {
    let registry = Registry::open_read_only(home.join("registry.sqlite")).unwrap();
    backup_workspace(&registry, ws_id, dest, None).unwrap();
}

#[test]
fn retention_keeps_newest_bundles_and_never_touches_foreign_paths() {
    let root = tempfile::tempdir().unwrap();
    let (home, ws_id) = setup(root.path(), "keep");
    std::fs::create_dir_all(root.path().join("pool")).unwrap();
    let b1 = root.path().join("pool/b1");
    let b2 = root.path().join("pool/b2");
    let b3 = root.path().join("pool/b3");
    backup(&home, &ws_id, &b1);
    sleep(Duration::from_millis(80));
    backup(&home, &ws_id, &b2);
    sleep(Duration::from_millis(80));
    backup(&home, &ws_id, &b3);

    // Foreign paths that must survive any retention run.
    let junk = root.path().join("pool/not-a-bundle");
    std::fs::create_dir_all(&junk).unwrap();
    std::fs::write(junk.join("keepme.txt"), "precious").unwrap();
    let (other_home, other_id) = setup(&root.path().join("other"), "other");
    let other_bundle = root.path().join("pool/other-bundle");
    backup(&other_home, &other_id, &other_bundle);

    let removed = apply_backup_retention(&root.path().join("pool"), &ws_id, 2).unwrap();
    assert_eq!(
        removed,
        vec![b1.clone()],
        "only the oldest same-workspace bundle goes"
    );
    assert!(b2.is_dir() && b3.is_dir());
    assert!(
        junk.join("keepme.txt").is_file(),
        "foreign junk is never touched"
    );
    assert!(other_bundle.is_dir(), "foreign bundles are never touched");

    let removed = apply_backup_retention(&root.path().join("pool"), &ws_id, 1).unwrap();
    assert_eq!(removed, vec![b2.clone()]);
    assert!(b3.is_dir());

    assert!(apply_backup_retention(&root.path().join("pool"), &ws_id, 0).is_err());
}

#[test]
fn backup_and_restore_are_audited_and_the_drill_detects_corruption() {
    let root = tempfile::tempdir().unwrap();
    let (home, ws_id) = setup(root.path(), "drill");
    let bundle = root.path().join("bundle");
    backup(&home, &ws_id, &bundle);

    // The live registry records the backup event (identifiers only).
    {
        let live = Registry::open_read_only(home.join("registry.sqlite")).unwrap();
        let events = live.list_audit(10).unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.action == "backup"
                    && e.target == format!("workspaces/{ws_id}/graph.sqlite")),
            "backup event missing: {events:?}"
        );
        assert!(
            events
                .iter()
                .all(|e| !e.target.contains("graph.sqlite-") || e.action == "backup"),
            "no unexpected targets: {events:?}"
        );
    }

    // Drill step 1: restore into a fresh home; the restored home carries a
    // restore audit record and a working graph.
    let restored = root.path().join("restored");
    restore_workspace_backup(&bundle, &restored, None).unwrap();
    {
        let registry = Registry::open_read_only(restored.join("registry.sqlite")).unwrap();
        assert_eq!(registry.resolve_workspace("drill").unwrap().id, ws_id);
        let events = registry.list_audit(10).unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.action == "restore" && e.target == bundle.display().to_string()),
            "restore event missing in the restored home: {events:?}"
        );
        let mut graph =
            Store::open(registry.workspace_db_path(&registry.resolve_workspace(&ws_id).unwrap()))
                .unwrap();
        graph.migrate().unwrap();
    }

    // Drill step 2: a corrupted bundle fails closed (checksum mismatch) and
    // never creates the destination.
    let corrupted = root.path().join("corrupted-bundle");
    let _ = std::fs::remove_dir_all(&corrupted);
    std::fs::create_dir_all(&corrupted).unwrap();
    let mut graph_bytes = std::fs::read(bundle.join("graph.sqlite")).unwrap();
    let mid = graph_bytes.len() / 2;
    graph_bytes[mid] ^= 0xff;
    std::fs::write(corrupted.join("graph.sqlite"), &graph_bytes).unwrap();
    std::fs::copy(
        bundle.join("registry.sqlite"),
        corrupted.join("registry.sqlite"),
    )
    .unwrap();
    let manifest = std::fs::read_to_string(bundle.join("manifest.json")).unwrap();
    std::fs::write(corrupted.join("manifest.json"), manifest).unwrap();
    let denied = root.path().join("must-not-exist");
    assert!(
        restore_workspace_backup(&corrupted, &denied, None).is_err(),
        "a corrupted bundle must be rejected"
    );
    assert!(
        !denied.exists(),
        "a failed restore must not leave a home behind"
    );

    // Drill step 3: the intact bundle still restores after the failed attempt.
    let recovered = root.path().join("recovered");
    restore_workspace_backup(&bundle, &recovered, None).unwrap();
    let registry = Registry::open_read_only(recovered.join("registry.sqlite")).unwrap();
    assert_eq!(registry.resolve_workspace(&ws_id).unwrap().slug, "drill");
}

#[test]
fn registry_mutators_are_audited_with_identifiers_only() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path().join("registry.sqlite")).unwrap();
    let secret_root = root.path().join("secret-source");
    std::fs::create_dir_all(&secret_root).unwrap();
    std::fs::write(secret_root.join("classified.txt"), "TOP SECRET content").unwrap();

    let ws = registry.create_workspace("audited", "Audited").unwrap();
    let project = registry.add_project(&ws.id, "core", "Core").unwrap();
    let source = registry
        .add_source(
            &ws.id,
            Some(&project.id),
            "src",
            &secret_root,
            graphity_store::registry::SourceKind::Code,
        )
        .unwrap();
    registry.rename_workspace(&ws.id, "audited2").unwrap();
    registry
        .set_source_enabled(&ws.id, &source.id, false)
        .unwrap();
    registry
        .unregister_source(&ws.id, &source.id, true)
        .unwrap();
    registry.remove_project(&ws.id, &project.id, true).unwrap();

    let events = registry.list_audit(50).unwrap();
    let actions: Vec<&str> = events.iter().map(|e| e.action.as_str()).collect();
    for expected in [
        "workspace.create",
        "project.add",
        "source.add",
        "workspace.rename",
        "source.set_enabled",
        "source.remove",
        "project.remove",
    ] {
        assert!(
            actions.contains(&expected),
            "`{expected}` not audited: {actions:?}"
        );
    }
    // Identifiers only: neither the source root path nor any content appears.
    let serialized = format!("{events:?}");
    assert!(
        !serialized.contains("classified.txt"),
        "audit leaks a path: {serialized}"
    );
    assert!(
        !serialized.contains("TOP SECRET"),
        "audit leaks content: {serialized}"
    );
    // Newest first ordering.
    let seqs: Vec<i64> = events.iter().map(|e| e.seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    sorted.reverse();
    assert_eq!(seqs, sorted, "list_audit must be newest first");
}
