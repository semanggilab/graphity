//! `groundgraph ingest` — Graphity T1.05/T1.06 entry point: incrementally index
//! one registered source's text and structured documents into the workspace
//! graph (`~/.graphity/`), optionally with a bounded semantic worker.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use groundgraph_engine::command_provider::CommandProvider;
use groundgraph_engine::controller::{Controller, Mode, RoutePolicy};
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
    pub mode: String,
    pub max_calls: usize,
    pub worker_external: bool,
    pub allow_external: bool,
    pub json: bool,
}

/// `$GRAPHITY_HOME` or `~/.graphity` (ADR-011): never inside an indexed repo.
pub(crate) fn default_registry() -> Result<PathBuf> {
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
    let mut store =
        Store::open(registry.workspace_db_path_checked(&ws)?).context("opening workspace graph")?;
    store.migrate()?;
    let opts = IngestOptions::default();
    let mode = Mode::parse(&args.mode).ok_or_else(|| {
        anyhow!(
            "unknown --mode `{}` (structural|semantic|adaptive|deep)",
            args.mode
        )
    })?;
    if args.semantic_worker.is_none() && matches!(mode, Mode::Semantic | Mode::Deep) {
        return Err(anyhow!("--mode {} requires --semantic-worker", args.mode));
    }
    let report: IngestReport = match &args.semantic_worker {
        // structural mode never reaches a model, even if a worker is configured
        None => ingest_structural(&mut store, &source.id, &source.root_path, &opts)?,
        Some(_) if mode == Mode::Structural => {
            ingest_structural(&mut store, &source.id, &source.root_path, &opts)?
        }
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
            let adapter = SemanticAdapter::new(provider, policy);
            let mut controller = Controller::new(
                adapter,
                RoutePolicy {
                    mode,
                    max_model_calls: args.max_calls,
                    ..RoutePolicy::default()
                },
            );
            let ctx = format!("policy:{}|mode:{}", ws.policy_version, mode.as_str());
            ingest_semantic(
                &mut store,
                &source.id,
                &source.root_path,
                &opts,
                &mut controller,
                &ctx,
            )?
        }
    };
    let allowed_sources = registry
        .list_sources(&ws.id, None)?
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.id)
        .collect();
    let rr = groundgraph_engine::resolver::resolve_workspace(
        &mut store,
        &groundgraph_engine::resolver::ResolveOptions {
            allowed_sources: Some(allowed_sources),
            ..Default::default()
        },
        None,
    )?;
    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "references": {"resolved": rr.resolved, "ambiguous": rr.ambiguous, "unresolved": rr.unresolved, "skipped_unchanged": rr.skipped_unchanged},
                "workspace": ws.slug, "source": source.slug,
                "generation": report.index.generation,
                "scanned": report.scanned, "hashed": report.hashed, "reused": report.reused,
                "extracted": report.index.extracted, "removed": report.index.removed,
                "renamed": report.index.renamed, "unchanged": report.index.unchanged,
                "failed": report.index.failed, "skipped": report.skipped,
                "model_calls": report.model_calls, "rejected": report.rejected,
                "skipped_sections": report.skipped_sections,
                "deferred_sections": report.deferred_sections,
                "partial": report.deferred_sections > 0,
            })
        );
    } else {
        println!(
            "ingest {}/{}: generation {} · extracted {} · removed {} · unchanged {} · failed {} · skipped {} · model calls {} · deferred sections {}",
            ws.slug, source.slug, report.index.generation, report.index.extracted.len(),
            report.index.removed.len(), report.index.unchanged, report.index.failed.len(),
            report.skipped.len(), report.model_calls, report.deferred_sections
        );
        println!(
            "references: {} resolved · {} ambiguous · {} unresolved",
            rr.resolved, rr.ambiguous, rr.unresolved
        );
        for (p, why) in &report.index.failed {
            eprintln!("  stale (will retry): {p}: {why}");
        }
    }
    if report.index.failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!(
            "{} file(s) failed and remain stale",
            report.index.failed.len()
        ))
    }
}
