//! CLI e2e tests for `graphity uninstall`.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use assert_cmd::Command;
use predicates::str::contains;

/// Lay out an install the way scripts/install.sh does:
/// `<install>/<ver>/bin/{graphity,graphity-mcp}` + links in `<bin>`.
fn fake_install(install: &Path, bin: &Path, versions: &[&str]) {
    fs::create_dir_all(bin).unwrap();
    for v in versions {
        let vbin = install.join(v).join("bin");
        fs::create_dir_all(&vbin).unwrap();
        fs::write(vbin.join("graphity"), "#!/bin/sh\n").unwrap();
        fs::write(vbin.join("graphity-mcp"), "#!/bin/sh\n").unwrap();
    }
    let last = versions.last().unwrap();
    for name in ["graphity", "graphity-mcp"] {
        symlink(install.join(last).join("bin").join(name), bin.join(name)).unwrap();
    }
}

fn uninstall(home: &Path, install: &Path, bin: &Path) -> Command {
    let mut cmd = Command::cargo_bin("graphity").unwrap();
    cmd.current_dir(home).env("HOME", home).args([
        "uninstall",
        "--install-dir",
        install.to_str().unwrap(),
        "--bin-dir",
        bin.to_str().unwrap(),
    ]);
    cmd
}

#[test]
fn without_yes_only_prints_the_plan_and_removes_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (install, bin) = (tmp.path().join("opt"), tmp.path().join("bin"));
    fake_install(&install, &bin, &["0.2.0"]);

    uninstall(tmp.path(), &install, &bin)
        .assert()
        .success()
        .stdout(contains("0.2.0"))
        .stdout(contains("--yes"));

    assert!(install.join("0.2.0/bin/graphity").is_file());
    assert!(bin.join("graphity").symlink_metadata().is_ok());
}

#[test]
fn yes_removes_all_versions_and_links_but_keeps_runtime_data() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (install, bin) = (tmp.path().join("opt"), tmp.path().join("bin"));
    fake_install(&install, &bin, &["0.2.0", "1.0.0"]);
    let data = tmp.path().join(".graphity/evidence");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("keep.txt"), "x").unwrap();

    uninstall(tmp.path(), &install, &bin)
        .arg("--yes")
        .assert()
        .success();

    assert!(!install.exists(), "empty install dir is removed");
    assert!(bin.join("graphity").symlink_metadata().is_err());
    assert!(bin.join("graphity-mcp").symlink_metadata().is_err());
    assert!(data.join("keep.txt").is_file(), "runtime data must stay");
}

#[test]
fn foreign_binaries_and_unrelated_install_entries_are_never_removed() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (install, bin) = (tmp.path().join("opt"), tmp.path().join("bin"));
    fake_install(&install, &bin, &["1.0.0"]);
    // A foreign `graphity` (regular file, e.g. a dev build) replaces the link.
    fs::remove_file(bin.join("graphity")).unwrap();
    fs::write(bin.join("graphity"), "foreign").unwrap();
    // Something else living next to the versioned dirs.
    fs::create_dir_all(install.join("notes")).unwrap();
    fs::write(install.join("notes/todo.txt"), "x").unwrap();

    uninstall(tmp.path(), &install, &bin)
        .arg("--yes")
        .assert()
        .success()
        .stdout(contains("not managed"));

    assert_eq!(fs::read_to_string(bin.join("graphity")).unwrap(), "foreign");
    assert!(install.join("notes/todo.txt").is_file());
    assert!(!install.join("1.0.0").exists());
    assert!(bin.join("graphity-mcp").symlink_metadata().is_err());
}

#[test]
fn link_pointing_outside_the_install_dir_is_left_alone() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (install, bin) = (tmp.path().join("opt"), tmp.path().join("bin"));
    fake_install(&install, &bin, &["1.0.0"]);
    let elsewhere = tmp.path().join("dev/graphity");
    fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    fs::write(&elsewhere, "dev").unwrap();
    fs::remove_file(bin.join("graphity")).unwrap();
    symlink(&elsewhere, bin.join("graphity")).unwrap();

    uninstall(tmp.path(), &install, &bin)
        .arg("--yes")
        .assert()
        .success();

    assert!(bin.join("graphity").symlink_metadata().is_ok());
    assert!(elsewhere.is_file());
}

#[test]
fn nothing_installed_is_a_clean_noop() {
    let tmp = tempfile::TempDir::new().unwrap();
    uninstall(tmp.path(), &tmp.path().join("opt"), &tmp.path().join("bin"))
        .arg("--yes")
        .assert()
        .success()
        .stdout(contains("No Graphity installation found"));
}
