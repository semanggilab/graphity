use assert_cmd::Command;
#[test]
fn new_operator_can_register_index_query_and_recover_a_workspace() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let source = root.path().join("docs");
    std::fs::create_dir(&source).unwrap();
    let legacy = root.path().join(".groundgraph");
    std::fs::create_dir(&legacy).unwrap();
    std::fs::write(legacy.join("stats.jsonl"), b"sentinel\n").unwrap();
    let file = source.join("guide.md");
    std::fs::write(&file, "# Guide\n\nquartz onboarding\n").unwrap();
    let run = || {
        let mut c = Command::cargo_bin("groundgraph").unwrap();
        c.current_dir(root.path()).env("GRAPHITY_HOME", &home);
        c
    };
    run()
        .args(["workspace", "create", "pilot"])
        .assert()
        .success();
    run()
        .args(["project", "add", "--workspace", "pilot", "demo"])
        .assert()
        .success();
    run()
        .args([
            "source",
            "add",
            "--workspace",
            "pilot",
            "--project",
            "demo",
            "--name",
            "docs",
            "--path",
        ])
        .arg(&source)
        .assert()
        .success();
    run()
        .args(["ingest", "--workspace", "pilot", "--source", "docs"])
        .assert()
        .success();
    run()
        .args([
            "query",
            "--workspace",
            "pilot",
            "--verify-freshness",
            "quartz onboarding",
        ])
        .assert()
        .success();
    let bundle = root.path().join("bundle");
    let restored = root.path().join("restored");
    run()
        .args(["backup", "--workspace", "pilot"])
        .arg(&bundle)
        .assert()
        .success();
    run()
        .arg("restore")
        .arg(&bundle)
        .arg(&restored)
        .assert()
        .success();
    run()
        .env("GRAPHITY_HOME", &restored)
        .args([
            "query",
            "--workspace",
            "pilot",
            "--verify-freshness",
            "quartz onboarding",
        ])
        .assert()
        .success();
    assert_eq!(
        std::fs::read(legacy.join("stats.jsonl")).unwrap(),
        b"sentinel\n"
    );
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "# Guide\n\nquartz onboarding\n"
    );
}

#[cfg(unix)]
#[test]
fn onboarding_rejects_nonprivate_registry_and_registry_inside_source() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let open_home = root.path().join("open");
    std::fs::create_dir(&open_home).unwrap();
    std::fs::set_permissions(&open_home, std::fs::Permissions::from_mode(0o755)).unwrap();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &open_home)
        .args(["workspace", "create", "pilot"])
        .assert()
        .failure();
    assert!(!open_home.join("registry.sqlite").exists());
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let home = source.join("state");
    Command::cargo_bin("groundgraph")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .args(["workspace", "create", "pilot"])
        .assert()
        .success();
    Command::cargo_bin("groundgraph")
        .unwrap()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .args([
            "source",
            "add",
            "--workspace",
            "pilot",
            "--name",
            "all",
            "--path",
        ])
        .arg(&source)
        .assert()
        .failure();
}
