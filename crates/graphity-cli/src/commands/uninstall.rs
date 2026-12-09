//! `graphity uninstall`: remove the binaries put in place by `scripts/install.sh`.
//!
//! Layout managed by the installer: `<install-dir>/<version>/bin/graphity` plus
//! `graphity` / `graphity-mcp` symlinks in `<bin-dir>`. Only those artefacts are
//! removed. Runtime data (`~/.graphity`), per-repo `.graphity/` directories,
//! installed agent skills and MCP configuration are never touched, and links
//! or files that were not created by the installer are reported and kept.

use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};

use crate::exit_code::bail_user;

const LINK_NAMES: [&str; 2] = ["graphity", "graphity-mcp"];

pub struct UninstallArgs {
    pub install_dir: Option<PathBuf>,
    pub bin_dir: Option<PathBuf>,
    pub yes: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    versions: Vec<PathBuf>,
    links: Vec<PathBuf>,
    kept: Vec<(PathBuf, &'static str)>,
}

pub fn run(args: UninstallArgs) -> Result<()> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let install_dir = resolve(args.install_dir, "GRAPHITY_INSTALL_DIR", &home, ".local/opt/graphity")?;
    let bin_dir = resolve(args.bin_dir, "GRAPHITY_BIN_DIR", &home, ".local/bin")?;
    let plan = build_plan(&install_dir, &bin_dir)?;

    if plan.versions.is_empty() && plan.links.is_empty() {
        println!("No Graphity installation found (install dir {}, bin dir {}).", install_dir.display(), bin_dir.display());
        report_kept(&plan);
        return Ok(());
    }

    let verb = if args.yes { "Removing" } else { "Would remove" };
    for p in &plan.versions {
        println!("{verb} {}", p.display());
    }
    for p in &plan.links {
        println!("{verb} {}", p.display());
    }
    report_kept(&plan);

    if !args.yes {
        println!("Nothing was removed. Re-run with --yes to uninstall.");
        return Ok(());
    }
    execute(&plan, &install_dir)?;
    println!("Graphity uninstalled. Runtime data (~/.graphity), repository .graphity/ directories and agent skills were left untouched.");
    Ok(())
}

fn report_kept(plan: &Plan) {
    for (p, why) in &plan.kept {
        println!("Kept {} ({why})", p.display());
    }
}

fn resolve(flag: Option<PathBuf>, var: &str, home: &Option<PathBuf>, default_rel: &str) -> Result<PathBuf> {
    let path = match flag.or_else(|| env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)) {
        Some(p) => p,
        None => match home {
            Some(h) => h.join(default_rel),
            None => bail_user!("HOME is not set; pass --install-dir and --bin-dir"),
        },
    };
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        bail_user!("path must be absolute and free of '..': {}", path.display());
    }
    Ok(path)
}

fn build_plan(install_dir: &Path, bin_dir: &Path) -> Result<Plan> {
    let mut plan = Plan::default();
    let managed_install = install_dir
        .symlink_metadata()
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if managed_install {
        let mut entries: Vec<PathBuf> = fs::read_dir(install_dir)
            .with_context(|| format!("reading {}", install_dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();
        for p in entries {
            let is_real_dir = p.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false);
            if is_real_dir && p.join("bin/graphity").is_file() {
                plan.versions.push(p);
            } else {
                plan.kept.push((p, "not an installed Graphity version"));
            }
        }
    }
    for name in LINK_NAMES {
        let link = bin_dir.join(name);
        let Ok(meta) = link.symlink_metadata() else { continue };
        let owned = meta.file_type().is_symlink()
            && fs::read_link(&link)
                .map(|t| bin_dir.join(t).starts_with(install_dir))
                .unwrap_or(false);
        if owned {
            plan.links.push(link);
        } else {
            plan.kept.push((link, "not managed by the Graphity installer"));
        }
    }
    Ok(plan)
}

fn execute(plan: &Plan, install_dir: &Path) -> Result<()> {
    // Links first so a failure part-way never leaves dangling PATH entries
    // pointing at a half-removed install.
    for link in &plan.links {
        fs::remove_file(link).with_context(|| format!("removing {}", link.display()))?;
    }
    for dir in &plan.versions {
        fs::remove_dir_all(dir).with_context(|| format!("removing {}", dir.display()))?;
    }
    // Drops the install root only when nothing else lives in it.
    let _ = fs::remove_dir(install_dir);
    Ok(())
}
