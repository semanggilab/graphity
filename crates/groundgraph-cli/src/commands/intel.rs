//! `intel` (T2.05): traceability coverage, drift, test selection, architecture
//! and security checks over the workspace graph. Read-only; JSON output.
use std::path::PathBuf;

use anyhow::{Context, Result};
use groundgraph_engine::intelligence::{analyze, IntelRequest, Rules};
use groundgraph_store::registry::Registry;

#[derive(Debug, clap::Args)]
pub struct IntelArgs {
    #[arg(long)]
    pub workspace: String,
    #[arg(long)]
    pub project: Option<String>,
    #[arg(long)]
    pub source: Option<String>,
    /// JSON rules file (layering rules, sensitive path prefixes); max 64 KiB.
    #[arg(long)]
    pub rules: Option<PathBuf>,
    /// Changed repo-relative paths; enables conservative test selection.
    #[arg(long = "changed")]
    pub changed: Vec<String>,
    /// Snapshot id/label used as the baseline for drift detection.
    #[arg(long)]
    pub baseline: Option<String>,
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

pub fn run(a: IntelArgs) -> Result<()> {
    let reg_path = match a.registry {
        Some(p) => p,
        None => super::ingest::default_registry()?,
    };
    let registry = Registry::open_read_only(&reg_path).context("opening registry")?;
    let rules = match &a.rules {
        Some(p) => {
            let meta = std::fs::metadata(p).context("reading rules file")?;
            if !meta.is_file() || meta.len() > 64 * 1024 {
                anyhow::bail!("rules must be a regular file of at most 64 KiB");
            }
            Rules::parse(&std::fs::read_to_string(p).context("reading rules file")?)?
        }
        None => Rules::default(),
    };
    let report = analyze(
        &registry,
        &IntelRequest {
            workspace: a.workspace,
            project: a.project,
            source: a.source,
            rules,
            changed_paths: a.changed,
            drift_baseline: a.baseline,
        },
    )?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
