//! `graphity ingest` — Graphity T1.05/T1.06 entry point: incrementally index
//! one registered source's text and structured documents into the workspace
//! graph (`~/.graphity/`), optionally with a bounded semantic worker.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use graphity_engine::command_provider::CommandProvider;
use graphity_engine::controller::{Controller, Mode, RoutePolicy};
use graphity_engine::ingest::{
    ingest_semantic, ingest_structural, ingest_structural_media, IngestOptions, IngestReport,
};
use graphity_engine::media_extract::{CommandMediaWorker, MediaPolicy};
use graphity_engine::office_extract::{CommandOcr, OcrHandle};
use graphity_engine::semantic_adapter::{Policy, SemanticAdapter};
use graphity_store::registry::Registry;
use graphity_store::Store;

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
    pub worker_timeout: Option<u64>,
    pub worker_external: bool,
    pub allow_external: bool,
    pub ocr_worker: Option<PathBuf>,
    pub ocr_worker_args: Vec<String>,
    pub ocr_external: bool,
    pub media_worker: Option<PathBuf>,
    pub media_worker_args: Vec<String>,
    pub media_consent: bool,
    pub media_external: bool,
    pub max_media_calls: usize,
    pub jobs: usize,
    pub json: bool,
    /// T3.02.A: allow configured workers to open network connections (the OS
    /// sandbox denies socket creation by default).
    pub worker_network: bool,
    /// T3.02.A: directories configured workers may write files under (the OS
    /// sandbox denies all writes by default).
    pub worker_write_roots: Vec<PathBuf>,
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

pub fn run(mut args: IngestRunArgs) -> Result<()> {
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
    let mut opts = IngestOptions {
        jobs: args.jobs,
        ..IngestOptions::default()
    };
    opts.scan.exclude_dirs =
        graphity_engine::ingest::nested_exclusions(&registry, &ws.id, &source)?;
    if let Some(program) = &args.ocr_worker {
        if args.ocr_external && !args.allow_external {
            return Err(anyhow!(
                "--ocr-external sends document content off-machine; pass --allow-external to confirm workspace policy permits it"
            ));
        }
        let worker = CommandProvider {
            id: "ocr-worker".into(),
            model: "ocr".into(),
            program: program.clone(),
            args: args.ocr_worker_args.clone(),
            external: args.ocr_external,
            max_output_bytes: 1024 * 1024,
            network: args.worker_network,
            write_roots: args.worker_write_roots.clone(),
        };
        let name = program
            .file_name()
            .map_or_else(|| "ocr-worker".to_string(), |n| n.to_string_lossy().into_owned());
        opts.ocr = OcrHandle(Some(std::sync::Arc::new(CommandOcr {
            name,
            worker,
            timeout: std::time::Duration::from_secs(120),
        })));
    }
    let mode = Mode::parse(&args.mode).ok_or_else(|| {
        anyhow!(
            "unknown --mode `{}` (structural|semantic|adaptive|deep)",
            args.mode
        )
    })?;
    // Opt-in config worker (`semantic.enabled` in config.yaml / .graphity.yaml).
    // An explicit --semantic-worker always wins; structural mode never calls a model.
    if args.semantic_worker.is_none() && mode != Mode::Structural {
        let graphity_home = reg_path.parent().map(PathBuf::from);
        let user_home = std::env::var_os("HOME").map(PathBuf::from);
        let graphity_home = std::env::var_os("GRAPHITY_HOME")
            .map(PathBuf::from)
            .or_else(|| user_home.as_ref().map(|h| h.join(".graphity")))
            .or(graphity_home);
        if let Some(home) = graphity_home {
            let path_env = std::env::var("PATH").unwrap_or_default();
            if let Some(w) = super::auto_worker::resolve(
                &home,
                &std::env::current_dir().context("current directory")?,
                user_home.as_deref(),
                &path_env,
            )? {
                args.semantic_worker = Some(w.program);
                args.worker_args = w.args;
                if args.model == "worker" {
                    if let Some(m) = w.model {
                        args.model = m;
                    }
                }
                // the worker reaches a model: external + network, consented by the opt-in
                args.worker_external = true;
                args.allow_external = true;
                args.worker_network = true;
                args.worker_write_roots.extend(w.write_roots);
            }
        }
    }
    if let Some(program) = &args.media_worker {
        if mode == Mode::Structural {
            return Err(anyhow!(
                "--media-worker calls a model; --mode structural never does (use adaptive, semantic or deep)"
            ));
        }
        if !args.media_consent {
            return Err(anyhow!(
                "--media-worker sends image/audio/video content to a worker; pass --media-consent to confirm"
            ));
        }
        if args.media_external && !args.allow_external {
            return Err(anyhow!(
                "--media-external sends media off-machine; pass --allow-external to confirm workspace policy permits it"
            ));
        }
        let worker = CommandProvider {
            id: "media-worker".into(),
            model: "media".into(),
            program: program.clone(),
            args: args.media_worker_args.clone(),
            external: args.media_external,
            max_output_bytes: 1024 * 1024,
            network: args.worker_network,
            write_roots: args.worker_write_roots.clone(),
        };
        let name = program
            .file_name()
            .map_or_else(|| "media-worker".to_string(), |n| n.to_string_lossy().into_owned());
        opts.media_policy = MediaPolicy {
            worker: Some(std::sync::Arc::new(CommandMediaWorker {
                name,
                worker,
                timeout: std::time::Duration::from_secs(600),
            })),
            consent: true,
        };
        opts.max_media_calls = args.max_media_calls;
    }
    if args.semantic_worker.is_none() && matches!(mode, Mode::Semantic | Mode::Deep) {
        return Err(anyhow!("--mode {} requires --semantic-worker", args.mode));
    }
    let report: IngestReport = match &args.semantic_worker {
        // structural mode never reaches a model, even if a worker is configured
        // (a consented media worker is allowed in non-structural modes only; the
        // flag validation above already rejected it for `--mode structural`)
        None => ingest_structural_media(&mut store, &source.id, &source.root_path, &opts)?,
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
                network: args.worker_network,
                write_roots: args.worker_write_roots.clone(),
            };
            let route_policy = RoutePolicy {
                mode,
                max_model_calls: args.max_calls,
                ..RoutePolicy::default()
            };
            let mut policy = Policy::new(ws.id.clone());
            policy.allow_external = args.allow_external;
            policy.max_calls = match mode {
                Mode::Deep => route_policy
                    .max_model_calls
                    .saturating_mul(route_policy.deep_multiplier),
                _ => route_policy.max_model_calls,
            };
            if let Some(secs) = args.worker_timeout {
                policy.timeout = std::time::Duration::from_secs(secs);
            }
            let adapter = SemanticAdapter::new(provider, policy);
            let mut controller = Controller::new(adapter, route_policy);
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
    // T2.03: revision views are resolved in isolation. The ordinary partition
    // never contains a view, and a view only ever resolves against itself, so
    // conflicting copies of the same code cannot link to each other.
    let view_ids = registry.view_source_ids(&ws.id)?;
    let partition: std::collections::BTreeSet<String> = if view_ids.contains(&source.id) {
        std::collections::BTreeSet::from([source.id.clone()])
    } else {
        registry
            .list_sources(&ws.id, None)?
            .into_iter()
            .filter(|s| s.enabled && !view_ids.contains(&s.id))
            .map(|s| s.id)
            .collect()
    };
    let rr = graphity_engine::resolver::resolve_workspace(
        &mut store,
        &graphity_engine::resolver::ResolveOptions {
            allowed_sources: Some(partition),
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
                "model_calls": report.model_calls, "media_calls": report.media_calls, "rejected": report.rejected,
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
