//! CLI e2e tests for `graphity install`.

use std::fs;

use assert_cmd::Command;
use predicates::str::contains;
use serde_json::json;

#[test]
fn install_skill_agents_supports_local_and_global_locations() {
    let repo = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    for (location, base) in [("local", repo.path()), ("global", home.path())] {
        Command::cargo_bin("graphity")
            .unwrap()
            .current_dir(repo.path())
            .env("HOME", home.path())
            .args([
                "install",
                "--skill",
                "--agent",
                "agents",
                "--location",
                location,
            ])
            .assert()
            .success();
        assert!(base.join(".agents/skills/graphity/SKILL.md").is_file());
    }
}

#[test]
fn install_skill_for_supported_agents_and_preserve_existing_files() {
    let repo = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let run = || {
        let mut command = Command::cargo_bin("graphity").unwrap();
        command
            .current_dir(repo.path())
            .env("HOME", home.path())
            .args([
                "install",
                "--skill",
                "--location",
                "global",
                "--agent",
                "codex,claude,kilo,opencode",
            ]);
        command
    };
    run().assert().success();
    for path in [
        ".codex/skills",
        ".claude/skills",
        ".kilocode/skills",
        ".config/opencode/skills",
    ] {
        let skill = home.path().join(path).join("graphity/SKILL.md");
        assert!(fs::read_to_string(skill).unwrap().contains("# Graphity"));
    }
    let custom = home.path().join(".codex/skills/graphity/SKILL.md");
    fs::write(&custom, "custom skill").unwrap();
    run().assert().failure();
    assert_eq!(fs::read_to_string(custom).unwrap(), "custom skill");
}

#[test]
fn install_local_writes_cursor_and_claude_mcp_configs_preserving_siblings() {
    let repo = tempfile::TempDir::new().unwrap();
    let cursor_config = repo.path().join(".cursor/mcp.json");
    fs::create_dir_all(cursor_config.parent().unwrap()).unwrap();
    fs::write(
        &cursor_config,
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "other": { "command": "other-mcp" }
            }
        }))
        .unwrap()
            + "\n",
    )
    .unwrap();

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(repo.path())
        .args(["install", "--agent", "cursor,claude"])
        .assert()
        .success()
        .stdout(contains(".cursor/mcp.json"))
        .stdout(contains(".mcp.json"));

    let repo_root = repo.path().canonicalize().unwrap();
    let repo_arg = repo_root.to_string_lossy();

    let cursor: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cursor_config).unwrap()).unwrap();
    assert_eq!(cursor["mcpServers"]["graphity"]["command"], "graphity-mcp");
    assert_eq!(
        cursor["mcpServers"]["graphity"]["args"],
        json!(["--repo-root", repo_arg.as_ref()])
    );
    assert_eq!(cursor["mcpServers"]["other"]["command"], "other-mcp");

    let claude_config = repo.path().join(".mcp.json");
    let claude: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_config).unwrap()).unwrap();
    assert_eq!(claude["mcpServers"]["graphity"]["command"], "graphity-mcp");
    assert_eq!(
        claude["mcpServers"]["graphity"]["args"],
        json!(["--repo-root", repo_arg.as_ref()])
    );
}

#[test]
fn install_dry_run_reports_targets_without_writing_files() {
    let repo = tempfile::TempDir::new().unwrap();

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(repo.path())
        .args(["install", "--agent", "cursor,claude", "--dry-run"])
        .assert()
        .success()
        .stdout(contains("dry run"))
        .stdout(contains(".cursor/mcp.json"))
        .stdout(contains(".mcp.json"));

    assert!(!repo.path().join(".cursor/mcp.json").exists());
    assert!(!repo.path().join(".mcp.json").exists());
}

#[test]
fn install_global_codex_writes_codex_toml_under_home() {
    let repo = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();

    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .args(["install", "--location", "global", "--agent", "codex"])
        .assert()
        .success()
        .stdout(contains(".codex/config.toml"));

    let toml = fs::read_to_string(home.path().join(".codex/config.toml")).unwrap();
    assert!(toml.contains("[mcp_servers.graphity]"));
    assert!(toml.contains("command = \"graphity-mcp\""));
}
