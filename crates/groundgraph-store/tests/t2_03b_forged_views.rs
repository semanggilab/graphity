//! T2.03.B independent adversarial checks for revision views (registry level).
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use groundgraph_store::registry::{Registry, SourceKind, ViewKind};

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.email=t@example.invalid", "-c", "user.name=t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn reg() -> (tempfile::TempDir, Registry) {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let r = Registry::open(d.path().join("registry.sqlite")).unwrap();
    (d, r)
}

struct Repo {
    _d: tempfile::TempDir,
    base: PathBuf,
    wt: PathBuf,
}

fn repo() -> Repo {
    let d = tempfile::tempdir().unwrap();
    let base = d.path().canonicalize().unwrap().join("base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("a.md"), "# A\n").unwrap();
    let wt = d.path().canonicalize().unwrap().join("wt");
    assert!(git(&base, &["init", "-q", "-b", "main"]));
    assert!(git(&base, &["add", "."]));
    assert!(git(&base, &["commit", "-q", "-m", "i"]));
    assert!(git(
        &base,
        &["worktree", "add", "-q", "-b", "f", wt.to_str().unwrap()]
    ));
    Repo { _d: d, base, wt }
}

#[test]
fn genuine_worktree_is_classified_as_git_worktree() {
    let r = repo();
    let (_h, mut reg) = reg();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", &r.base, SourceKind::Mixed)
        .unwrap();
    let (_, v) = reg.add_view(&ws.id, "base", "f", &r.wt, "f").unwrap();
    assert_eq!(v.kind, ViewKind::GitWorktree);
}

#[test]
fn forged_git_file_pointing_at_another_worktrees_admin_dir_is_not_a_worktree() {
    let r = repo();
    let admin = std::fs::read_dir(r.base.join(".git/worktrees"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let evil = tempfile::tempdir().unwrap();
    std::fs::write(
        evil.path().join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    let (_h, mut reg) = reg();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", &r.base, SourceKind::Mixed)
        .unwrap();
    let res = reg.add_view(&ws.id, "base", "evil", evil.path(), "f");
    assert!(res.is_err(), "forged worktree claim accepted: {res:?}");
}

#[test]
fn git_symlink_and_garbage_git_files_are_rejected() {
    let r = repo();
    let (_h, mut reg) = reg();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", &r.base, SourceKind::Mixed)
        .unwrap();
    let a = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(r.base.join(".git"), a.path().join(".git")).unwrap();
    assert!(reg.add_view(&ws.id, "base", "s1", a.path(), "x").is_err());
    let b = tempfile::tempdir().unwrap();
    std::fs::write(b.path().join(".git"), "x".repeat(10_000)).unwrap();
    assert!(reg.add_view(&ws.id, "base", "s2", b.path(), "x").is_err());
    let c = tempfile::tempdir().unwrap();
    std::fs::write(c.path().join(".git"), b"gitdir: \xff\xfe\n").unwrap();
    assert!(reg.add_view(&ws.id, "base", "s3", c.path(), "x").is_err());
    // nothing half-registered
    assert!(reg.list_views(&ws.id, None).unwrap().is_empty());
}

#[test]
fn view_root_equal_to_or_hidden_behind_symlink_to_base_is_rejected() {
    let r = repo();
    let (_h, mut reg) = reg();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", &r.base, SourceKind::Mixed)
        .unwrap();
    assert!(reg.add_view(&ws.id, "base", "same", &r.base, "x").is_err());
    let d = tempfile::tempdir().unwrap();
    let link = d.path().join("link");
    std::os::unix::fs::symlink(&r.base, &link).unwrap();
    assert!(reg.add_view(&ws.id, "base", "viasym", &link, "x").is_err());
}

#[test]
fn non_view_sources_cannot_be_relabelled_or_removed_as_views() {
    let (_h, mut reg) = reg();
    let a = tempfile::tempdir().unwrap();
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", a.path(), SourceKind::Mixed)
        .unwrap();
    assert!(reg.relabel_view(&ws.id, "base", "x").is_err());
    assert!(reg.remove_view(&ws.id, "base", true).is_err());
    // base is still there
    assert!(reg.resolve_source(&ws.id, "base").is_ok());
}

#[test]
fn view_labels_reject_control_characters_and_huge_values() {
    let (_h, mut reg) = reg();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let ws = reg.create_workspace("w", "W").unwrap();
    reg.add_source(&ws.id, None, "base", a.path(), SourceKind::Mixed)
        .unwrap();
    assert!(reg.add_view(&ws.id, "base", "v", b.path(), "a\nb").is_err());
    assert!(reg
        .add_view(&ws.id, "base", "v", b.path(), &"x".repeat(129))
        .is_err());
    assert!(reg.add_view(&ws.id, "base", "v", b.path(), "").is_err());
}
