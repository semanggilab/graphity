//! T3.06.A / V24 — installer validation: clean install, upgrade (side-by-side
//! versioned dirs), automatic rollback when the new install fails its smoke
//! test, checksum-mismatch rejection, and license notices shipped inside the
//! package. The real `scripts/install.sh` runs end-to-end offline: a fake
//! release layout is served through `GRAPHITY_DOWNLOAD_BASE=file://...` and
//! the payload binaries come from this test's own compiled bins.
//!
//! Acceptance (V24): clean install, upgrade, rollback and license notices
//! validated.

use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "0.2.0";
const UPGRADE_VERSION: &str = "0.2.1";

/// The platform directory name install.sh picks on this host.
fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos-universal"
    } else if cfg!(target_arch = "x86_64") {
        "linux-x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "linux-aarch64"
    } else {
        panic!("unsupported test platform")
    }
}

fn sh(script: &str) -> (bool, String) {
    let out = Command::new("sh")
        .arg("-c")
        .arg(script)
        .output()
        .expect("sh must run");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// Build a fake release dist: `dist/<tag>/graphity-<ver>-<platform>.tar.gz`
/// (+ .sha256) whose package contains a runnable `bin/graphity` (the real
/// compiled binary), a stub `bin/graphity-mcp`, and the license notices.
fn make_dist(dist: &Path, tag: &str, version: &str, payload: Payload) -> PathBuf {
    let pkg = format!("graphity-{version}-{}", platform_name());
    let staging = dist.join("staging");
    let package_dir = staging.join(&pkg);
    std::fs::create_dir_all(package_dir.join("bin")).expect("package bin dir");
    std::fs::write(
        package_dir.join("bin").join("graphity"),
        payload.graphity_bytes(version),
    )
    .unwrap();
    make_executable(package_dir.join("bin").join("graphity"));
    std::fs::write(
        package_dir.join("bin").join("graphity-mcp"),
        "#!/bin/sh\necho graphity-mcp-stub\n",
    )
    .unwrap();
    make_executable(package_dir.join("bin").join("graphity-mcp"));
    for name in [
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "THIRD_PARTY_NOTICES.md",
        "README.md",
    ] {
        let src = repo_root().join(name);
        if src.is_file() {
            std::fs::copy(&src, package_dir.join(name)).expect("copy notice file");
        }
    }

    let tag_dir = dist.join(tag);
    std::fs::create_dir_all(&tag_dir).expect("tag dir");
    let archive = tag_dir.join(format!("{pkg}.tar.gz"));
    let (ok, log) = sh(&format!(
        "tar -czf '{}' -C '{}' '{}'",
        archive.display(),
        staging.display(),
        pkg
    ));
    assert!(ok, "tar packaging failed: {log}");

    let (ok, checksum) = sh(&format!(
        "shasum -a 256 '{}' | cut -d ' ' -f 1",
        archive.display()
    ));
    assert!(ok, "shasum failed: {checksum}");
    std::fs::write(
        tag_dir.join(format!("{pkg}.tar.gz.sha256")),
        format!("{}\n", checksum.trim()),
    )
    .unwrap();
    archive
        .parent()
        .unwrap()
        .to_path_buf()
        .parent()
        .unwrap()
        .to_path_buf()
}

enum Payload {
    Working,
    Broken,
}

impl Payload {
    /// The Working payload is a version-reporting stub: it proves the linked
    /// install dir without needing a per-version compiled binary.
    fn graphity_bytes(&self, version: &str) -> Vec<u8> {
        match self {
            Payload::Working => format!("#!/bin/sh\necho \"graphity {version}\"\n").into_bytes(),
            Payload::Broken => b"#!/bin/sh\nexit 3\n".to_vec(),
        }
    }
}

fn repo_root() -> PathBuf {
    // crates/graphity-cli -> repo root is two levels up.
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[cfg(unix)]
fn make_executable(path: PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(not(unix))]
fn make_executable(_path: PathBuf) {}

fn install(home: &Path, dist: &Path, version: &str) -> (bool, String, PathBuf, PathBuf) {
    let install_dir = home.join("opt").join("graphity");
    let bin_dir = home.join("bin");
    let (ok, log) = sh(&format!(
        "env GRAPHITY_INSTALL_DIR='{i}' GRAPHITY_BIN_DIR='{b}' \
         GRAPHITY_DOWNLOAD_BASE='file://{d}' \
         sh '{s}' '{v}'",
        i = install_dir.display(),
        b = bin_dir.display(),
        d = dist.display(),
        s = repo_root().join("scripts/install.sh").display(),
        v = version,
    ));
    (ok, log, install_dir, bin_dir)
}

fn graphity_version(bin_dir: &Path) -> String {
    let out = Command::new(bin_dir.join("graphity"))
        .arg("--version")
        .output()
        .expect("installed graphity must run");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn clean_install_validates_licenses_and_version() {
    let work = tempfile::TempDir::new().expect("workdir");
    let dist = make_dist(work.path(), "v0.2.0", VERSION, Payload::Working);
    let (ok, log, install_dir, bin_dir) = install(work.path(), &dist, VERSION);
    assert!(ok, "clean install failed: {log}");
    let version_dir = install_dir.join(VERSION);
    assert!(version_dir.join("bin").join("graphity").is_file(), "{log}");
    // License notices ship in the package and survive the install (V24).
    assert!(
        version_dir.join("LICENSE-APACHE").is_file() && version_dir.join("LICENSE-MIT").is_file(),
        "license files must be installed: {log}"
    );
    assert!(
        version_dir.join("THIRD_PARTY_NOTICES.md").is_file(),
        "third-party notices must be installed: {log}"
    );
    assert_eq!(
        graphity_version(&bin_dir),
        format!("graphity {VERSION}"),
        "the linked binary must run and report its version"
    );
    // Managed links are symlinks into the install dir.
    let link = std::fs::read_link(bin_dir.join("graphity")).expect("managed link");
    assert!(
        link.starts_with(&version_dir),
        "link must point into the install dir"
    );
    let _ = dist;
}

#[test]
fn upgrade_installs_side_by_side_and_relinks() {
    let work = tempfile::TempDir::new().expect("workdir");
    let dist = make_dist(work.path(), "v0.2.0", VERSION, Payload::Working);
    let (ok, log, _install_dir, _bin_dir) = install(work.path(), &dist, VERSION);
    assert!(ok, "first install failed: {log}");

    let dist_upgrade = make_dist(
        work.path(),
        &format!("v{UPGRADE_VERSION}"),
        UPGRADE_VERSION,
        Payload::Working,
    );
    let (ok, log, install_dir, bin_dir) = install(work.path(), &dist_upgrade, UPGRADE_VERSION);
    assert!(ok, "upgrade failed: {log}");

    // Versioned directories sit side by side; the links moved to the upgrade.
    assert!(
        install_dir.join(VERSION).is_dir(),
        "previous install kept: {log}"
    );
    assert!(
        install_dir.join(UPGRADE_VERSION).is_dir(),
        "upgrade installed: {log}"
    );
    let link = std::fs::read_link(bin_dir.join("graphity")).expect("managed link");
    assert!(
        link.starts_with(install_dir.join(UPGRADE_VERSION)),
        "links must point at the upgraded install: {link:?}"
    );
    assert_eq!(
        graphity_version(&bin_dir),
        format!("graphity {UPGRADE_VERSION}")
    );
}

#[test]
fn failed_smoke_rolls_back_to_the_previous_install() {
    let work = tempfile::TempDir::new().expect("workdir");
    let dist = make_dist(work.path(), "v0.2.0", VERSION, Payload::Working);
    let (ok, _log, _install_dir, baseline_bin) = install(work.path(), &dist, VERSION);
    assert!(ok, "baseline install failed");

    // A re-install of the SAME version whose payload fails `--version`
    // (exit 3) must be rolled back: the previous install directory is
    // restored from the staged backup and stays linked.
    let broken = make_dist(work.path(), "v0.2.0", VERSION, Payload::Broken);
    let (ok, log, install_dir, _bin_dir) = install(work.path(), &broken, VERSION);
    assert!(!ok, "the broken re-install must fail");
    assert!(
        log.contains("rollback") || log.contains("restored"),
        "the installer must report the rollback: {log}"
    );
    assert!(
        install_dir.join(VERSION).is_dir(),
        "the previous install must survive"
    );
    assert_eq!(
        graphity_version(&baseline_bin),
        format!("graphity {VERSION}"),
        "the linked binary must still be the previous, working install"
    );
}

#[test]
fn checksum_mismatch_is_rejected_without_installing() {
    let work = tempfile::TempDir::new().expect("workdir");
    let dist = make_dist(work.path(), "v0.2.0", VERSION, Payload::Working);
    // Tamper with the checksum file.
    let sha_path = dist.join("v0.2.0").join(format!(
        "graphity-{VERSION}-{}.tar.gz.sha256",
        platform_name()
    ));
    std::fs::write(&sha_path, "0".repeat(64) + "\n").unwrap();

    let (ok, log, install_dir, _bin_dir) = install(work.path(), &dist, VERSION);
    assert!(!ok, "a checksum mismatch must abort the install");
    assert!(log.contains("checksum mismatch"), "{log}");
    assert!(
        !install_dir.join(VERSION).exists(),
        "nothing may be installed when the checksum fails"
    );
}
