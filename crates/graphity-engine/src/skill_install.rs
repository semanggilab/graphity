//! Shared installation of the bundled agent skill.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

const SKILL: &str = include_str!("../../../skills/graphity/SKILL.md");
const WORKER: &str = include_str!("../../../skills/graphity/scripts/semantic-worker.sh");
const REFERENCE_FILES: &[(&str, &str)] = &[
    (
        "administration.md",
        include_str!("../../../skills/graphity/references/administration.md"),
    ),
    (
        "business-candidates.md",
        include_str!("../../../skills/graphity/references/business-candidates.md"),
    ),
    (
        "code-intelligence.md",
        include_str!("../../../skills/graphity/references/code-intelligence.md"),
    ),
    (
        "context-retrieval.md",
        include_str!("../../../skills/graphity/references/context-retrieval.md"),
    ),
    (
        "dead-code.md",
        include_str!("../../../skills/graphity/references/dead-code.md"),
    ),
    (
        "document-intelligence.md",
        include_str!("../../../skills/graphity/references/document-intelligence.md"),
    ),
    (
        "freshness.md",
        include_str!("../../../skills/graphity/references/freshness.md"),
    ),
    (
        "graph-export.md",
        include_str!("../../../skills/graphity/references/graph-export.md"),
    ),
    (
        "history.md",
        include_str!("../../../skills/graphity/references/history.md"),
    ),
    (
        "impact-analysis.md",
        include_str!("../../../skills/graphity/references/impact-analysis.md"),
    ),
    (
        "indexing.md",
        include_str!("../../../skills/graphity/references/indexing.md"),
    ),
    (
        "mcp.md",
        include_str!("../../../skills/graphity/references/mcp.md"),
    ),
    (
        "porting.md",
        include_str!("../../../skills/graphity/references/porting.md"),
    ),
    (
        "query.md",
        include_str!("../../../skills/graphity/references/query.md"),
    ),
    (
        "semantic-extraction.md",
        include_str!("../../../skills/graphity/references/semantic-extraction.md"),
    ),
    (
        "traceability.md",
        include_str!("../../../skills/graphity/references/traceability.md"),
    ),
    (
        "troubleshooting.md",
        include_str!("../../../skills/graphity/references/troubleshooting.md"),
    ),
    (
        "workspace.md",
        include_str!("../../../skills/graphity/references/workspace.md"),
    ),
];

pub fn install_skill(base: &Path, agent: &str, global: bool, dry_run: bool) -> Result<PathBuf> {
    let relative = match (agent, global) {
        ("agents", _) => ".agents/skills",
        ("codex", _) => ".codex/skills",
        ("claude", _) => ".claude/skills",
        ("kilo", _) => ".kilo/skills",
        ("opencode", true) => ".config/opencode/skills",
        ("opencode", false) => ".opencode/skills",
        _ => bail!("unsupported skill agent"),
    };
    let skill_dir = base.join(relative).join("graphity");
    let path = skill_dir.join("SKILL.md");
    let worker = skill_dir.join("scripts/semantic-worker.sh");
    let mut plans: Vec<(PathBuf, &str, bool)> =
        vec![(path.clone(), SKILL, false), (worker.clone(), WORKER, true)];
    for (name, content) in REFERENCE_FILES {
        plans.push((skill_dir.join("references").join(name), *content, false));
    }
    // Validate every target before writing anything, so a refusal leaves no partial install.
    for (target, content, _) in &plans {
        if target.exists() && std::fs::read_to_string(target)? != *content {
            bail!(
                "refusing to overwrite existing skill file at {}",
                target.display()
            );
        }
    }
    if !dry_run {
        for (target, content, executable) in &plans {
            write_new(target, content, *executable)?;
        }
    }
    Ok(path)
}

fn write_new(path: &Path, content: &str, executable: bool) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().context("skill path has no parent")?)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(content.as_bytes())?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_target_writes_into_dot_agents_and_is_idempotent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = install_skill(tmp.path(), "agents", false, false).unwrap();
        assert_eq!(path, tmp.path().join(".agents/skills/graphity/SKILL.md"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SKILL);
        // Re-installing identical content succeeds without error.
        assert_eq!(
            install_skill(tmp.path(), "agents", false, false).unwrap(),
            path
        );
    }

    #[test]
    fn installs_bundled_semantic_worker_executable() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let skill = install_skill(tmp.path(), "claude", false, false).unwrap();
        let worker = skill.parent().unwrap().join("scripts/semantic-worker.sh");
        assert_eq!(std::fs::read_to_string(&worker).unwrap(), WORKER);
        assert_ne!(worker.metadata().unwrap().permissions().mode() & 0o111, 0);
        // Idempotent; a locally modified worker is never overwritten.
        install_skill(tmp.path(), "claude", false, false).unwrap();
        std::fs::write(&worker, "custom").unwrap();
        assert!(install_skill(tmp.path(), "claude", false, false).is_err());
        assert_eq!(std::fs::read_to_string(&worker).unwrap(), "custom");
    }

    #[test]
    fn dry_run_does_not_write() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = install_skill(tmp.path(), "codex", false, true).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn installs_reference_modules_next_to_the_skill() {
        let tmp = tempfile::TempDir::new().unwrap();
        let skill = install_skill(tmp.path(), "claude", false, false).unwrap();
        let references = skill.parent().unwrap().join("references");
        let mut installed: Vec<String> = std::fs::read_dir(&references)
            .expect("references dir must exist")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        installed.sort();
        let mut expected: Vec<&str> = REFERENCE_FILES.iter().map(|(name, _)| *name).collect();
        expected.sort();
        assert_eq!(
            installed, expected,
            "installed reference set must match the bundled set"
        );
        for (name, content) in REFERENCE_FILES {
            let path = references.join(name);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), *content);
        }
        // Idempotent; a locally modified reference module is never overwritten.
        install_skill(tmp.path(), "claude", false, false).unwrap();
        let first = references.join(REFERENCE_FILES[0].0);
        std::fs::write(&first, "custom").unwrap();
        assert!(install_skill(tmp.path(), "claude", false, false).is_err());
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "custom");
    }

    #[test]
    fn refuses_to_overwrite_modified_skill() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = install_skill(tmp.path(), "claude", false, false).unwrap();
        std::fs::write(&path, "custom").unwrap();
        assert!(install_skill(tmp.path(), "claude", false, false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "custom");
    }

    #[test]
    fn rejects_unknown_agent_and_scopes_opencode_by_global_flag() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(install_skill(tmp.path(), "nope", false, true).is_err());
        let global = install_skill(tmp.path(), "opencode", true, true).unwrap();
        let local = install_skill(tmp.path(), "opencode", false, true).unwrap();
        assert!(global.starts_with(tmp.path().join(".config/opencode")));
        assert!(local.starts_with(tmp.path().join(".opencode")));
    }
}
