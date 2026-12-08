//! `graphity jobs` and `graphity audit` — T3.03 operational observability.
//!
//! `jobs` lists index job metrics (status, origin, bounded content-free error
//! summaries). By default it reads the repo-local graph database (what
//! `graphity index` records into); `--workspace` reads a registry-scoped
//! workspace database instead. `audit` lists the registry's operations audit
//! trail (identifiers only). Neither surface ever exposes source content:
//! that is the R21 contract.

use std::path::PathBuf;

use anyhow::Result;
use graphity_store::registry::Registry;

pub struct JobsArgs {
    pub repo_root: PathBuf,
    pub workspace: Option<String>,
    pub registry: Option<PathBuf>,
    pub limit: usize,
    pub json: bool,
}

pub fn jobs(args: JobsArgs) -> Result<()> {
    let (db_path, label) = match &args.workspace {
        Some(selector) => {
            let registry_path = match &args.registry {
                Some(path) => path.clone(),
                None => crate::commands::ingest::default_registry()?,
            };
            let registry = Registry::open_read_only(&registry_path)?;
            let ws = registry.resolve_workspace(selector)?;
            let id = ws.id.clone();
            let slug = ws.slug.clone();
            let path = registry.workspace_db_path_checked(&ws)?;
            (path, format!("workspace {slug} ({id})"))
        }
        None => {
            let path = graphity_engine::config::storage_path_for_repo(&args.repo_root)?;
            (path, format!("repository {}", args.repo_root.display()))
        }
    };
    let jobs = graphity_store::job_metrics::list_index_jobs(&db_path, args.limit)?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "scope": label,
                "jobs": jobs,
            }))?
        );
        return Ok(());
    }
    println!("index jobs for {label}");
    if jobs.is_empty() {
        println!("  (no index jobs recorded yet)");
    }
    for job in jobs {
        println!(
            "  {}  {:8}  {:9}  started {}  finished {}",
            job.job_id,
            job.status,
            job.origin,
            job.started_at,
            job.finished_at.as_deref().unwrap_or("-"),
        );
        for e in &job.errors {
            println!("    ! {}: {}", e.path, e.error_kind);
        }
    }
    Ok(())
}

pub struct AuditArgs {
    pub registry: Option<PathBuf>,
    pub limit: usize,
    pub json: bool,
}

pub fn audit(args: AuditArgs) -> Result<()> {
    let registry_path = match args.registry {
        Some(path) => path,
        None => crate::commands::ingest::default_registry()?,
    };
    let registry = Registry::open_read_only(&registry_path)?;
    let events = registry.list_audit(args.limit)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&events)?);
        return Ok(());
    }
    println!("operations audit (newest first)");
    if events.is_empty() {
        println!("  (no audit events recorded yet)");
    }
    for e in events {
        println!(
            "  {:4}  {}  {:5}  {:18}  {}",
            e.seq, e.ts, e.outcome, e.action, e.target
        );
    }
    Ok(())
}
