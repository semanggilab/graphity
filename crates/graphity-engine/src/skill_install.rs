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
