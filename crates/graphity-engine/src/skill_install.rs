//! Shared installation of the bundled agent skill.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

const SKILL: &str = include_str!("../../../skills/graphity/SKILL.md");

pub fn install_skill(base: &Path, agent: &str, global: bool, dry_run: bool) -> Result<PathBuf> {
    let relative = match (agent, global) {
        ("agents", _) => ".agents/skills",
        ("codex", _) => ".codex/skills",
        ("claude", _) => ".claude/skills",
        ("kilo", _) => ".kilocode/skills",
        ("opencode", true) => ".config/opencode/skills",
        ("opencode", false) => ".opencode/skills",
        _ => bail!("unsupported skill agent"),
    };
    let path = base.join(relative).join("graphity/SKILL.md");
    if path.exists() {
        if std::fs::read_to_string(&path)? != SKILL {
            bail!("refusing to overwrite existing skill at {}", path.display());
        }
    } else if !dry_run {
        std::fs::create_dir_all(path.parent().context("skill path has no parent")?)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(SKILL.as_bytes())?;
    }
    Ok(path)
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
    fn dry_run_does_not_write() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = install_skill(tmp.path(), "codex", false, true).unwrap();
        assert!(!path.exists());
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
