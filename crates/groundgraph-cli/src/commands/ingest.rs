//! `groundgraph ingest` — Graphity T1.05/T1.06 entry point: incrementally index
//! one registered source's text and structured documents into the workspace
//! graph (`~/.graphity/`), optionally with a bounded semantic worker.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use groundgraph_engine::command_provider::CommandProvider;
use groundgraph_engine::ingest::{ingest_semantic, ingest_structural, IngestOptions, IngestReport};
use groundgraph_engine::semantic_adapter::{Policy, SemanticAdapter};
use groundgraph_store::registry::Registry;
use groundgraph_store::Store;

#[derive(Debug, Clone)]
pub struct IngestRunArgs {
    pub workspace: String,
    pub source: String,
    pub registry: Option<PathBuf>,
    pub semantic_worker: Option<PathBuf>,
    pub worker_args: Vec<String>,
    pub model: String,
    pub worker_external: bool,
    pub allow_external: bool,
    pub json: bool,
}

/// `$GRAPHITY_HOME` or `~/.graphity` (ADR-011): never inside an indexed repo.
fn default_registry() -> Result<PathBuf> {
    let home = match std::env::var_os("GRAPHITY_HOME") {
        Some(h) => PathBuf::from(h),
        None => PathBuf::from(
            std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set; pass --registry"))?,
        )
        .join(".graphity"),
    };
    Ok(home.join("registry.sqlite"))
}

pub fn run(args: IngestRunArgs) -> Result<()> {
    let reg_path = match &args.registry {
        Some(p) => p.clone(),
        None => default_registry()?,
    };
    let registry = Registry::open(&reg_path).context("opening registry")?;
    let ws = registry.resolve_workspace(&args.workspace)?;
    let source = registry.resolve_source(&ws.id, &args.source)?;
    if !source.enabled {
        return Err(anyhow!("source `{}` is disabled", source.slug));
    }
    let mut store = Store::open(registry.workspace_db_path(&ws)).context("opening workspace graph")?;
    store.migrate()?;
    let opts = IngestOptions::default();
    let report: IngestReport = match &args.semantic_worker {
        None => ingest_structural(&mut store, &source.id, &source.root_path, &opts)?,
        Some(program) => {
            let provider = CommandProvider {
                id: "worker".into(),
                model: args.model.clone(),
                program: program.clone(),
                args: args.worker_args.clone(),
                external: args.worker_external,
                max_output_bytes: 64 * 1024,
            };
            let mut policy = Policy::new(ws.id.clone());
            policy.allow_external = args.allow_external;
            let mut adapter = SemanticAdapter::new(provider, policy);
            let ctx = format!("policy:{}", ws.policy_version);
            ingest_semantic(&mut store, &source.id, &source.root_path, &opts, &mut adapter, &ctx)?
        }
    };
    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "workspace": ws.slug, "source": source.slug,
                "generation": report.index.generation,
                "scanned": report.scanned, "hashed": report.hashed, "reused": report.reused,
                "extracted": report.index.extracted, "removed": report.index.removed,
                "renamed": report.index.renamed, "unchanged": report.index.unchanged,
                "failed": report.index.failed, "skipped": report.skipped,
                "model_calls": report.model_calls, "rejected": report.rejected,
            })
        );
    } else {
        println!(
            "ingest {}/{}: generation {} · extracted {} · removed {} · unchanged {} · failed {} · skipped {} · model calls {}",
            ws.slug, source.slug, report.index.generation, report.index.extracted.len(),
            report.index.removed.len(), report.index.unchanged, report.index.failed.len(),
            report.skipped.len(), report.model_calls
        );
        for (p, why) in &report.index.failed {
            eprintln!("  stale (will retry): {p}: {why}");
        }
    }
    if report.index.failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!("{} file(s) failed and remain stale", report.index.failed.len()))
    }
}
