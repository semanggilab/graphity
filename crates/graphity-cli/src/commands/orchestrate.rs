//! Lean Engineering / Semanggi integration commands (T2.06): `events`,
//! `verify-plan`, `onboard`, `release`. JSON on stdout; fail closed.
use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use groundgraph_engine::intelligence::Rules;
use groundgraph_engine::orchestration::{onboard_plan, status_event, verification_plan, VerificationRequest};
use groundgraph_store::registry::{Registry, SourceKind};
use groundgraph_store::Store;

fn registry_path(r: Option<PathBuf>) -> Result<PathBuf> {
    match r {
        Some(p) => Ok(p),
        None => super::ingest::default_registry(),
    }
}

fn load_rules(p: &Option<PathBuf>) -> Result<Rules> {
    match p {
        Some(p) => {
            let meta = std::fs::metadata(p).context("reading rules file")?;
            if !meta.is_file() || meta.len() > 64 * 1024 {
                return Err(anyhow!("rules must be a regular file of at most 64 KiB"));
            }
            Rules::parse(&std::fs::read_to_string(p)?)
        }
        None => Ok(Rules::default()),
    }
}

#[derive(Debug, clap::Args)]
pub struct EventsArgs {
    #[arg(long)]
    pub workspace: String,
    /// Report `changed` relative to this generation (poll-based orchestration).
    #[arg(long)]
    pub since_generation: Option<i64>,
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

pub fn events(a: EventsArgs) -> Result<()> {
    let reg = Registry::open_read_only(registry_path(a.registry)?)?;
    println!("{}", serde_json::to_string(&status_event(&reg, &a.workspace, a.since_generation)?)?);
    Ok(())
}

#[derive(Debug, clap::Args)]
pub struct VerifyPlanArgs {
    #[arg(long)]
    pub workspace: String,
    #[arg(long)]
    pub project: Option<String>,
    #[arg(long)]
    pub source: Option<String>,
    /// Requirement ids the task claims to satisfy (repeatable).
    #[arg(long = "requirement")]
    pub requirements: Vec<String>,
    #[arg(long = "changed")]
    pub changed: Vec<String>,
    #[arg(long)]
    pub baseline: Option<String>,
    #[arg(long)]
    pub rules: Option<PathBuf>,
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

pub fn verify_plan(a: VerifyPlanArgs) -> Result<()> {
    let reg = Registry::open_read_only(registry_path(a.registry)?)?;
    let plan = verification_plan(
        &reg,
        &VerificationRequest {
            workspace: a.workspace,
            project: a.project,
            source: a.source,
            requirement_ids: a.requirements,
            changed_paths: a.changed,
            baseline: a.baseline,
            rules: load_rules(&a.rules)?,
        },
    )?;
    println!("{}", serde_json::to_string(&plan)?);
    Ok(())
}

#[derive(Debug, clap::Args)]
pub struct OnboardArgs {
    #[arg(long)]
    pub workspace: String,
    #[arg(long)]
    pub path: PathBuf,
    /// Base slug for the suggested source(s).
    #[arg(long)]
    pub name: String,
    #[arg(long)]
    pub project: Option<String>,
    /// Register the suggested sources (default: plan only; nothing is written).
    #[arg(long)]
    pub apply: bool,
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

pub fn onboard(a: OnboardArgs) -> Result<()> {
    let plan = onboard_plan(&a.path, &a.name)?;
    let mut registered = Vec::new();
    if a.apply {
        let mut reg = Registry::open(registry_path(a.registry)?)?;
        reg.resolve_workspace(&a.workspace)?;
        let reg_dir = reg.path().parent().and_then(|p| p.canonicalize().ok());
        if reg_dir.is_some_and(|d| d.starts_with(&plan.root)) {
            return Err(anyhow!("registry must be outside the source root"));
        }
        for s in &plan.suggested_sources {
            let kind = match s.kind {
                "code" => SourceKind::Code,
                "documentation" => SourceKind::Documentation,
                _ => SourceKind::Mixed,
            };
            let src = reg.add_source(&a.workspace, a.project.as_deref(), &s.slug, &s.path, kind)?;
            registered.push(serde_json::json!({"source_id": src.id, "slug": src.slug, "path": src.root_path}));
        }
    }
    println!(
        "{}",
        serde_json::json!({"plan": plan, "applied": a.apply, "registered": registered,
            "next": "run `groundgraph ingest` for each registered source; onboarding never indexes or writes into the repository"})
    );
    Ok(())
}

#[derive(Debug, clap::Args)]
pub struct ReleaseArgs {
    #[arg(long)]
    pub workspace: String,
    #[arg(long)]
    pub source: String,
    /// Immutable snapshot label for this release.
    #[arg(long)]
    pub label: String,
    /// Requirement ids that must be fully traced (implementation + verification links).
    #[arg(long = "require")]
    pub require: Vec<String>,
    /// Proceed although blockers exist; they are recorded in the manifest.
    #[arg(long)]
    pub allow_partial: bool,
    /// Write the manifest here (must not exist).
    #[arg(long)]
    pub out: Option<PathBuf>,
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

pub fn release(a: ReleaseArgs) -> Result<()> {
    let path = registry_path(a.registry)?;
    let reg = Registry::open(&path)?;
    let ws = reg.resolve_workspace(&a.workspace)?;
    let src = reg.resolve_source(&ws.id, &a.source)?;
    if a.require.is_empty() && !a.allow_partial {
        return Err(anyhow!(
            "a release needs at least one --require <requirement id> (or --allow-partial to record an ungated release)"
        ));
    }
    let plan = verification_plan(
        &reg,
        &VerificationRequest {
            workspace: ws.id.clone(),
            source: Some(src.id.clone()),
            requirement_ids: a.require.clone(),
            ..Default::default()
        },
    )?;
    // Test selection is not part of a release gate; only index and traceability blockers are.
    let blockers: Vec<String> = plan
        .blockers
        .iter()
        .filter(|b| !b.starts_with("test coverage of the change"))
        .cloned()
        .collect();
    let event = status_event(&reg, &ws.id, None)?;
    let stale = event.sources.iter().find(|s| s.source_id == src.id).map_or(0, |s| s.stale_files);
    let mut all = blockers;
    if stale > 0 {
        all.push(format!("{stale} file(s) are stale after a failed extraction"));
    }
    if !all.is_empty() && !a.allow_partial {
        return Err(anyhow!("release blocked: {}", all.join("; ")));
    }
    // Fail before any side effect: the manifest target must not exist.
    if let Some(out) = &a.out {
        if std::fs::symlink_metadata(out).is_ok() {
            return Err(anyhow!("manifest path must not exist; no snapshot was created"));
        }
    }
    let mut store = Store::open(reg.workspace_db_path_checked(&ws)?)?;
    store.migrate()?;
    let rev = reg.view_of(&src.id)?.map(|v| v.label);
    let snap = store.snapshot_create(&src.id, &a.label, rev.as_deref())?;
    let snap = store.snapshot_pin(&snap.id, true)?;
    let manifest = serde_json::json!({
        "manifest": "graphity.release.v1",
        "release_label": a.label,
        "workspace_id": ws.id, "source_id": src.id,
        "snapshot": {"id": snap.id, "manifest_hash": snap.manifest_hash, "generation": snap.generation,
                     "files": snap.file_count, "stale_files": snap.stale_files, "partial": snap.partial(), "pinned": true},
        "traceability": {"total": plan.report.traceability.total, "traced": plan.report.traceability.traced,
                         "partial": plan.report.traceability.partial, "missing": plan.report.traceability.missing},
        "required": plan.requirements,
        "blockers_overridden": if a.allow_partial { all } else { Vec::new() },
        "verification_status": "not_verified",
        "note": "records graph state and evidence; it does not assert tests passed or approve a release",
    });
    let text = serde_json::to_string_pretty(&manifest)?;
    if let Some(out) = &a.out {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(out).context("manifest path must not exist")?;
        f.write_all(text.as_bytes())?;
    }
    println!("{text}");
    Ok(())
}
