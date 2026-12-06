//! V12 independent black-box verification: pilot release gate, backup restore
//! and branch switch on synthetic sources in an isolated fixture.
use assert_cmd::Command;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn run(home: &Path, cwd: &Path) -> Command {
    let mut c = Command::cargo_bin("groundgraph").unwrap();
    c.current_dir(cwd).env("GRAPHITY_HOME", home);
    c
}

fn query_json(home: &Path, cwd: &Path, args: &[&str]) -> (i32, Value) {
    let output = run(home, cwd)
        .args(["query", "--workspace", "pilot"])
        .args(args)
        .output()
        .unwrap();
    let code = output.status.code().unwrap();
    assert!(
        code == 0 || code == 4,
        "unexpected query exit {code}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    (code, serde_json::from_slice(&output.stdout).unwrap())
}

fn result_paths(response: &Value) -> Vec<String> {
    response["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap().to_string())
        .collect()
}

fn commit_all(repo: &Path, message: &str) {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "--quiet",
        "-m",
        message,
    ]);
}

fn git_quiet(repo: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pilot_release_gate_backs_up_restores_and_follows_branch_switch() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let repo = root.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| git_quiet(&repo, args);
    git(&["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("guide.md"), "# Guide\n\nquartz pilot fixture\n").unwrap();
    commit_all(&repo, "pilot fixture");

    let cli = |home: &Path| run(home, root.path());
    cli(&home)
        .args(["workspace", "create", "pilot"])
        .assert()
        .success();
    cli(&home)
        .args(["project", "add", "--workspace", "pilot", "demo"])
        .assert()
        .success();
    cli(&home)
        .args([
            "source",
            "add",
            "--workspace",
            "pilot",
            "--project",
            "demo",
            "--name",
            "repo",
            "--kind",
            "documentation",
            "--path",
        ])
        .arg(&repo)
        .assert()
        .success();
    cli(&home)
        .args(["ingest", "--workspace", "pilot", "--source", "repo"])
        .assert()
        .success();
    let (on_main_code, on_main) = query_json(
        &home,
        root.path(),
        &["--verify-freshness", "quartz pilot fixture"],
    );
    assert_eq!(on_main_code, 0);
    assert_eq!(on_main["freshness"], "current");
    assert!(result_paths(&on_main).iter().any(|p| p == "guide.md"));

    let bundle = root.path().join("bundle");
    cli(&home)
        .args(["backup", "--workspace", "pilot"])
        .arg(&bundle)
        .assert()
        .success();
    assert!(bundle.join("registry.sqlite").is_file());
    assert!(bundle.join("graph.sqlite").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&bundle).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "bundle must be owner-only");
    }

    git(&["switch", "--quiet", "-c", "feature"]);
    std::fs::write(
        repo.join("feature.md"),
        "# Feature\n\nquartz feature marker\n",
    )
    .unwrap();
    commit_all(&repo, "feature work");

    let restored = root.path().join("restored");
    cli(&home)
        .arg("restore")
        .arg(&bundle)
        .arg(&restored)
        .assert()
        .success();
    let (snapshot_code, snapshot) = query_json(&restored, root.path(), &["quartz"]);
    let snapshot_paths = result_paths(&snapshot);
    assert!(snapshot_paths.iter().any(|p| p == "guide.md"));
    assert!(
        !snapshot_paths.iter().any(|p| p == "feature.md"),
        "restored bundle must stay at its backup-time generation"
    );
    assert_eq!(snapshot["freshness"], "stale");
    assert_eq!(snapshot["partial"], true);
    assert_eq!(
        snapshot_code, 4,
        "a stale restored graph must report partial, never silent success"
    );

    cli(&home)
        .args(["ingest", "--workspace", "pilot", "--source", "repo"])
        .assert()
        .success();
    let (on_feature_code, on_feature) = query_json(
        &home,
        root.path(),
        &["--verify-freshness", "quartz feature marker"],
    );
    assert_eq!(on_feature_code, 0);
    assert_eq!(on_feature["freshness"], "current");
    assert!(result_paths(&on_feature).iter().any(|p| p == "feature.md"));

    git(&["switch", "--quiet", "main"]);
    cli(&home)
        .args(["ingest", "--workspace", "pilot", "--source", "repo"])
        .assert()
        .success();
    let (back_code, back_on_main) = query_json(
        &home,
        root.path(),
        &["--verify-freshness", "quartz pilot fixture"],
    );
    let paths = result_paths(&back_on_main);
    assert!(paths.iter().any(|p| p == "guide.md"));
    assert!(!paths.iter().any(|p| p == "feature.md"));
    assert_eq!(back_on_main["freshness"], "current");
    assert_eq!(back_code, 0);
}

#[test]
fn restore_fails_closed_on_tampered_bundle_and_backup_refuses_unknown_workspace() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let source = root.path().join("docs");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("note.md"), "# Note\n\nquartz tamper fixture\n").unwrap();
    let cli = |home: &Path| run(home, root.path());
    cli(&home)
        .args(["workspace", "create", "pilot"])
        .assert()
        .success();
    cli(&home)
        .args([
            "source",
            "add",
            "--workspace",
            "pilot",
            "--name",
            "docs",
            "--kind",
            "documentation",
            "--path",
        ])
        .arg(&source)
        .assert()
        .success();
    cli(&home)
        .args(["ingest", "--workspace", "pilot", "--source", "docs"])
        .assert()
        .success();

    let missing_ws_bundle: PathBuf = root.path().join("missing-ws-bundle");
    cli(&home)
        .args(["backup", "--workspace", "does-not-exist"])
        .arg(&missing_ws_bundle)
        .assert()
        .failure();
    assert!(!missing_ws_bundle.exists());

    let bundle = root.path().join("bundle");
    cli(&home)
        .args(["backup", "--workspace", "pilot"])
        .arg(&bundle)
        .assert()
        .success();
    let graph = bundle.join("graph.sqlite");
    let mut tampered = std::fs::read(&graph).unwrap();
    tampered.push(b'x');
    std::fs::write(&graph, &tampered).unwrap();

    let restored = root.path().join("restored");
    cli(&home)
        .arg("restore")
        .arg(&bundle)
        .arg(&restored)
        .assert()
        .failure();
    assert!(
        !restored.exists(),
        "failed restore must not leave a destination behind"
    );
}

#[test]
fn packaging_and_benchmark_scripts_reject_invalid_invocations() {
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("scripts");
    let package = scripts.join("package_t1_local.sh");
    let benchmark = scripts.join("benchmark_t1.sh");
    let scratch = tempfile::tempdir().unwrap();
    Command::new("bash")
        .arg(&package)
        .current_dir(scratch.path())
        .assert()
        .code(64);
    Command::new("bash")
        .arg(&benchmark)
        .current_dir(scratch.path())
        .assert()
        .code(64);
    Command::new("bash")
        .arg(&benchmark)
        .arg("/nonexistent/binary")
        .current_dir(scratch.path())
        .assert()
        .failure();
}
