use assert_cmd::Command;
use serde_json::{json, Value};

#[test]
fn skill_install_requires_authority_and_preserves_existing_skill() {
    let home = tempfile::tempdir().unwrap();
    let request = format!(
        "{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"install_skill","arguments":{"agent":"codex"}}})
    );
    let call = |enabled: bool| {
        let mut cmd = Command::cargo_bin("graphity-mcp").unwrap();
        cmd.arg("--graphity")
            .env("HOME", home.path())
            .env(
                "GRAPHITY_MCP_ALLOW_SKILL_INSTALL",
                if enabled { "1" } else { "0" },
            )
            .write_stdin(request.clone());
        let output = cmd.assert().success().get_output().stdout.clone();
        serde_json::from_slice::<Value>(&output).unwrap()
    };
    assert_eq!(call(false)["result"]["isError"], true);
    let path = home.path().join(".codex/skills/graphity/SKILL.md");
    assert!(!path.exists());
    assert_ne!(call(true)["result"]["isError"], true);
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("# Graphity"));
    std::fs::write(&path, "custom").unwrap();
    assert_eq!(call(true)["result"]["isError"], true);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "custom");
}

#[test]
fn skill_install_supports_all_agents_and_dry_run() {
    let home = tempfile::tempdir().unwrap();
    for (agent, directory) in [
        ("codex", ".codex/skills"),
        ("claude", ".claude/skills"),
        ("kilo", ".kilocode/skills"),
        ("opencode", ".config/opencode/skills"),
        ("agents", ".agents/skills"),
    ] {
        let path = home.path().join(directory).join("graphity/SKILL.md");
        for dry_run in [true, false] {
            let request = format!(
                "{}\n",
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"install_skill","arguments":{"agent":agent,"dry_run":dry_run}}})
            );
            let output = Command::cargo_bin("graphity-mcp")
                .unwrap()
                .arg("--graphity")
                .env("HOME", home.path())
                .env("GRAPHITY_MCP_ALLOW_SKILL_INSTALL", "1")
                .write_stdin(request)
                .assert()
                .success()
                .get_output()
                .stdout
                .clone();
            let response: Value = serde_json::from_slice(&output).unwrap();
            assert_ne!(response["result"]["isError"], true);
            assert_eq!(path.exists(), !dry_run);
        }
    }
}
