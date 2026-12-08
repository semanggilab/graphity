//! T2.03.A registry-level checks for revision views (R15/V15).
use std::os::unix::fs::PermissionsExt;

use graphity_store::registry::{Registry, SourceKind, ViewKind};

fn reg() -> (tempfile::TempDir, Registry) {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let r = Registry::open(d.path().join("registry.sqlite")).unwrap();
    (d, r)
}

#[test]
fn view_inherits_project_and_kind_and_is_a_distinct_source() {
    let (_h, mut r) = reg();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let ws = r.create_workspace("w", "W").unwrap();
    r.add_project("w", "p", "P").unwrap();
    let base = r
        .add_source(&ws.id, Some("p"), "base", a.path(), SourceKind::Code)
        .unwrap();
    let (v, info) = r
        .add_view(&ws.id, "base", "feat", b.path(), "feature/x")
        .unwrap();
    assert_ne!(v.id, base.id);
    assert_eq!(v.project_id, base.project_id);
    assert_eq!(v.kind, SourceKind::Code);
    assert_eq!(info.kind, ViewKind::Checkout);
    assert_eq!(info.label, "feature/x");
    assert!(r.view_of(&base.id).unwrap().is_none());
    assert_eq!(r.view_source_ids(&ws.id).unwrap().len(), 1);
}

#[test]
fn base_with_views_cannot_be_unregistered_and_duplicates_roll_back() {
    let (_h, mut r) = reg();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let ws = r.create_workspace("w", "W").unwrap();
    r.add_source(&ws.id, None, "base", a.path(), SourceKind::Mixed)
        .unwrap();
    r.add_view(&ws.id, "base", "feat", b.path(), "f").unwrap();
    assert!(r.unregister_source(&ws.id, "base", true).is_err());
    // same root again: rejected and no half-registered source is left behind
    assert!(r.add_view(&ws.id, "base", "feat2", b.path(), "g").is_err());
    assert!(r.resolve_source(&ws.id, "feat2").is_err());
    assert_eq!(r.list_views(&ws.id, None).unwrap().len(), 1);
    // after removing the view the base can be unregistered
    assert!(
        r.remove_view(&ws.id, "feat", false).is_err(),
        "confirmation required"
    );
    r.remove_view(&ws.id, "feat", true).unwrap();
    r.unregister_source(&ws.id, "base", true).unwrap();
}

#[test]
fn views_are_workspace_scoped_and_views_of_views_are_rejected() {
    let (_h, mut r) = reg();
    let (a, b, c) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let w1 = r.create_workspace("w1", "W1").unwrap();
    let w2 = r.create_workspace("w2", "W2").unwrap();
    r.add_source(&w1.id, None, "base", a.path(), SourceKind::Mixed)
        .unwrap();
    r.add_view(&w1.id, "base", "feat", b.path(), "f").unwrap();
    assert!(r.add_view(&w1.id, "feat", "vv", c.path(), "x").is_err());
    // another workspace cannot see or use the base
    assert!(r.add_view(&w2.id, "base", "x", c.path(), "x").is_err());
    assert!(r.list_views(&w2.id, None).unwrap().is_empty());
    assert!(r.relabel_view(&w2.id, "feat", "y").is_err());
    assert!(r.remove_view(&w2.id, "feat", true).is_err());
}

#[test]
fn registry_created_before_views_upgrades_in_place() {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = d.path().join("registry.sqlite");
    let a = tempfile::tempdir().unwrap();
    {
        let mut r = Registry::open(&path).unwrap();
        let ws = r.create_workspace("w", "W").unwrap();
        r.add_source(&ws.id, None, "base", a.path(), SourceKind::Mixed)
            .unwrap();
    }
    // simulate a pre-T2.03 registry: drop the v2 objects and the version row
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "DROP TRIGGER source_view_base_is_not_view_ins; DROP TABLE source_view; DELETE FROM schema_version WHERE version >= 2;",
        )
        .unwrap();
    }
    // read-only access to the old schema keeps working and reports no views
    let ro = Registry::open_read_only(&path).unwrap();
    assert!(ro.list_views("w", None).unwrap().is_empty());
    drop(ro);
    let mut r = Registry::open(&path).unwrap();
    let b = tempfile::tempdir().unwrap();
    r.add_view("w", "base", "feat", b.path(), "f").unwrap();
    assert_eq!(
        Registry::open_read_only(&path)
            .unwrap()
            .list_views("w", None)
            .unwrap()
            .len(),
        1
    );
}

#[cfg(unix)]
#[test]
fn forged_and_cross_repository_worktree_claims_are_rejected() {
    let (_h, mut r) = reg();
    let ws = r.create_workspace("w", "W").unwrap();
    let base = tempfile::tempdir().unwrap();
    let base_root = base.path().canonicalize().unwrap();
    std::fs::create_dir_all(base_root.join(".git/worktrees/wt1")).unwrap();
    r.add_source(&ws.id, None, "base", &base_root, SourceKind::Code)
        .unwrap();
    let wt = tempfile::tempdir().unwrap();
    let wt_root = wt.path().canonicalize().unwrap();
    let admin = base_root.join(".git/worktrees/wt1");
    // .git file points into the base's worktrees dir but the back-link is missing
    std::fs::write(
        wt_root.join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    assert!(r.add_view(&ws.id, "base", "v", &wt_root, "l").is_err());
    // back-link points at a different checkout
    std::fs::write(admin.join("gitdir"), "/nonexistent/.git\n").unwrap();
    assert!(r.add_view(&ws.id, "base", "v", &wt_root, "l").is_err());
    // correct back-link: verified as a git worktree
    std::fs::write(
        admin.join("gitdir"),
        format!("{}\n", wt_root.join(".git").display()),
    )
    .unwrap();
    let (_, v) = r.add_view(&ws.id, "base", "v", &wt_root, "l").unwrap();
    assert_eq!(v.kind, ViewKind::GitWorktree);
    // oversized .git file is rejected
    let big = tempfile::tempdir().unwrap();
    std::fs::write(
        big.path().join(".git"),
        "gitdir: ".to_string() + &"a".repeat(5000),
    )
    .unwrap();
    assert!(r.add_view(&ws.id, "base", "big", big.path(), "l").is_err());
    // a symlinked .git is rejected
    let sl = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&admin, sl.path().join(".git")).unwrap();
    assert!(r.add_view(&ws.id, "base", "sl", sl.path(), "l").is_err());
}
