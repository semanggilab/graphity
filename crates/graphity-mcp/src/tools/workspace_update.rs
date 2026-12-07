//! Explicitly authorized structural updates, separate from MCP read authority.
use std::collections::BTreeSet;
use std::ffi::OsStr;

use anyhow::{anyhow, Result};
use groundgraph_engine::ingest::{ingest_structural, IngestOptions};
use groundgraph_engine::resolver::{resolve_workspace, ResolveOptions};
use groundgraph_store::Store;
use serde_json::{json, Value};

use super::{graphity_registry, object_schema};
use crate::protocol::ToolDescriptor;

pub fn descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "update_graph",
        description: "Structurally update enabled sources in a workspace scope. Requires separate server-side write authority; model calls are disabled.",
        input_schema: object_schema(json!({
            "workspace": {"type":"string", "minLength":1},
            "project": {"type":"string", "minLength":1},
            "source": {"type":"string", "minLength":1}
        }), &["workspace"]),
    }
}

pub fn call(args: &Value) -> Result<Value> {
    if std::env::var_os("GRAPHITY_MCP_ALLOW_WRITE").as_deref() != Some(OsStr::new("1")) {
        return Err(anyhow!("MCP write authority is not enabled"));
    }
    let workspace = args
        .get("workspace")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("workspace required"))?;
    let registry = graphity_registry()?;
    let ws = registry.resolve_workspace(workspace)?;
    let write_workspaces = std::env::var("GRAPHITY_MCP_WRITE_WORKSPACES").unwrap_or_default();
    if write_workspaces.len() > 65_536 || !write_workspaces.split(',').any(|id| id.trim() == ws.id)
    {
        return Err(anyhow!(
            "MCP write authority is not granted for this workspace"
        ));
    }
    let project = args
        .get("project")
        .and_then(Value::as_str)
        .map(|p| registry.resolve_project(&ws.id, p))
        .transpose()?;
    let selected_source = args
        .get("source")
        .and_then(Value::as_str)
        .map(|s| registry.resolve_source(&ws.id, s))
        .transpose()?;
    if selected_source
        .as_ref()
        .is_some_and(|source| !source.enabled)
    {
        return Err(anyhow!("source is disabled"));
    }
    let all = registry.list_sources_bounded(&ws.id, None)?;
    if all.len() > 1000 {
        return Err(anyhow!("too many sources in workspace"));
    }
    let selected: Vec<_> = all
        .iter()
        .filter(|s| s.enabled)
        .filter(|s| {
            project
                .as_ref()
                .is_none_or(|p| s.project_id.as_deref().is_none_or(|id| id == p.id))
        })
        .filter(|s| {
            selected_source
                .as_ref()
                .is_none_or(|selected| selected.id == s.id)
        })
        .collect();
    if selected.is_empty() {
        return Err(anyhow!("no enabled sources in update scope"));
    }
    if selected.len() > 32 {
        return Err(anyhow!("update scope exceeds 32 sources; narrow the scope"));
    }
    if selected
        .iter()
        .any(|s| s.root_path.canonicalize().ok().as_ref() != Some(&s.root_path))
    {
        return Err(anyhow!(
            "a registered source root is unavailable or changed"
        ));
    }
    let allowed: BTreeSet<String> = all
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.id.clone())
        .collect();
    let mut store = Store::open(registry.workspace_db_path_checked(&ws)?)
        .map_err(|_| anyhow!("cannot open workspace graph"))?;
    store
        .migrate()
        .map_err(|_| anyhow!("cannot migrate workspace graph"))?;
    let mut reports = Vec::new();
    let mut successes = 0usize;
    for source in &selected {
        if source.root_path.canonicalize().ok().as_ref() != Some(&source.root_path) {
            reports.push(json!({"source_id":source.id,"failed":1,"root_changed":true}));
            continue;
        }
        let mut opts = IngestOptions::default();
        match groundgraph_engine::ingest::nested_exclusions(&registry, &ws.id, source) {
            Ok(ex) => opts.scan.exclude_dirs = ex,
            Err(_) => {
                reports.push(json!({"source_id":source.id,"failed":1,"error":"cannot resolve nested sources"}));
                continue;
            }
        }
        match ingest_structural(&mut store, &source.id, &source.root_path, &opts) {
            Ok(report) => {
                let root_changed =
                    source.root_path.canonicalize().ok().as_ref() != Some(&source.root_path);
                let failed = root_changed || !report.index.failed.is_empty();
                if !failed {
                    successes += 1;
                }
                reports.push(json!({"source_id":source.id,"scanned":report.scanned,"extracted":report.index.extracted.len(),"removed":report.index.removed.len(),"failed":report.index.failed.len(),"skipped":report.skipped.len(),"root_changed":root_changed}));
            }
            Err(_) => reports
                .push(json!({"source_id":source.id,"failed":1,"error":"source update failed"})),
        }
    }
    // Revision views resolve in isolation (T2.03): ordinary sources never link
    // to a view and a view only resolves against itself.
    let view_ids = registry.view_source_ids(&ws.id)?;
    let ordinary: BTreeSet<String> = allowed
        .iter()
        .filter(|id| !view_ids.contains(*id))
        .cloned()
        .collect();
    let resolution = if successes > 0 {
        let mut combined = resolve_workspace(
            &mut store,
            &ResolveOptions {
                allowed_sources: Some(ordinary),
                ..Default::default()
            },
            None,
        )
        .ok();
        for v in selected.iter().filter(|s| view_ids.contains(&s.id)) {
            let r = resolve_workspace(
                &mut store,
                &ResolveOptions {
                    allowed_sources: Some(BTreeSet::from([v.id.clone()])),
                    ..Default::default()
                },
                None,
            );
            match (&mut combined, r) {
                (Some(c), Ok(r)) => c.truncated |= r.truncated,
                _ => combined = None,
            }
        }
        combined
    } else {
        None
    };
    let generation = store.current_generation()?;
    let resolution_partial = resolution.as_ref().is_none_or(|result| result.truncated);
    let mut warnings = vec!["source coverage and freshness are not fully assessed"];
    if successes != selected.len() {
        warnings.push("one or more source updates failed");
    }
    if resolution.is_none() {
        warnings.push("relationship resolution failed or was skipped");
    } else if resolution_partial {
        warnings.push("relationship resolution reached its limit");
    }
    Ok(
        json!({"workspace_id":ws.id,"source_id":if selected.len()==1 {Some(selected[0].id.as_str())} else {None},
        "generation":generation,"sources":reports,"partial":true,"resolution_partial":resolution_partial,
        "warnings":warnings}),
    )
}
