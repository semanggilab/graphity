//! Read-only tools for agent/orchestrator workflows (T2.06): freshness events,
//! verification planning, engineering intelligence and historical snapshots.
//! They never index, snapshot, delete or register anything.
use anyhow::{anyhow, Result};
use groundgraph_engine::history::query_snapshot;
use groundgraph_engine::intelligence::{analyze, IntelRequest, Rules};
use groundgraph_engine::orchestration::{status_event, verification_plan, VerificationRequest};
use groundgraph_store::Store;
use serde_json::{json, Value};

use super::{graphity_registry, object_schema};
use crate::protocol::ToolDescriptor;

fn s(args: &Value, k: &str) -> Option<String> {
    args.get(k).and_then(Value::as_str).map(str::to_string)
}
fn list(args: &Value, k: &str) -> Vec<String> {
    args.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
fn req_ws(args: &Value) -> Result<String> {
    s(args, "workspace").ok_or_else(|| anyhow!("workspace required"))
}

pub const NAMES: &[&str] = &[
    "get_status_event",
    "plan_verification",
    "intel_report",
    "list_snapshots",
    "query_snapshot",
    "diff_snapshots",
];

pub fn descriptors() -> Vec<ToolDescriptor> {
    let ws = json!({"type":"string","minLength":1});
    let paths = json!({"type":"array","maxItems":100,"items":{"type":"string","minLength":1,"maxLength":4096}});
    vec![
        ToolDescriptor {
            name: "get_status_event",
            description: "Orchestrator status event: generation, per-source indexed/stale file counts, revision-change and view metadata. Pass since_generation to learn whether anything changed. Freshness is `unknown` unless verified.",
            input_schema: object_schema(json!({"workspace": ws, "since_generation": {"type":"integer","minimum":0}}), &["workspace"]),
        },
        ToolDescriptor {
            name: "plan_verification",
            description: "Verification controller: gate the requirements a task claims to satisfy, select candidate tests with evidence and say whether to run the full suite. Never runs tests; `verification_status` is always not_verified.",
            input_schema: object_schema(json!({
                "workspace": ws, "project": ws, "source": ws,
                "requirement_ids": {"type":"array","maxItems":100,"items":{"type":"string","minLength":1,"maxLength":64}},
                "changed_paths": paths, "baseline": ws
            }), &["workspace"]),
        },
        ToolDescriptor {
            name: "intel_report",
            description: "Traceability coverage, drift against a snapshot baseline, conservative test selection, and optional architecture/security checks. Linked tests are not passing tests.",
            input_schema: object_schema(json!({
                "workspace": ws, "project": ws, "source": ws,
                "changed_paths": paths, "baseline": ws,
                "rules_json": {"type":"string","maxLength":65536}
            }), &["workspace"]),
        },
        ToolDescriptor {
            name: "list_snapshots",
            description: "List immutable historical snapshots of a workspace (optionally one source).",
            input_schema: object_schema(json!({"workspace": ws, "source": ws}), &["workspace"]),
        },
        ToolDescriptor {
            name: "query_snapshot",
            description: "Query the graph as it was at a snapshot. Results reflect snapshot time, not the current files.",
            input_schema: object_schema(json!({
                "workspace": ws, "snapshot": ws, "query": ws, "limit": {"type":"integer","minimum":1,"maximum":100}
            }), &["workspace", "snapshot", "query"]),
        },
        ToolDescriptor {
            name: "diff_snapshots",
            description: "Compare two snapshots of the same source: exact counts and capped id lists of added/removed/changed files, nodes and edges.",
            input_schema: object_schema(json!({"workspace": ws, "from": ws, "to": ws}), &["workspace", "from", "to"]),
        },
    ]
}

fn store(registry: &groundgraph_store::registry::Registry, workspace: &str) -> Result<Store> {
    let ws = registry.resolve_workspace(workspace)?;
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Err(anyhow!(
            "workspace graph does not exist; index a source first"
        ));
    }
    Ok(Store::open_read_only(path)?)
}

pub fn call(name: &str, args: &Value) -> Result<Value> {
    let registry = graphity_registry()?;
    let workspace = req_ws(args)?;
    match name {
        "get_status_event" => {
            let since = args.get("since_generation").and_then(Value::as_i64);
            Ok(serde_json::to_value(status_event(
                &registry, &workspace, since,
            )?)?)
        }
        "plan_verification" => {
            let plan = verification_plan(
                &registry,
                &VerificationRequest {
                    workspace,
                    project: s(args, "project"),
                    source: s(args, "source"),
                    requirement_ids: list(args, "requirement_ids"),
                    changed_paths: list(args, "changed_paths"),
                    baseline: s(args, "baseline"),
                    rules: Rules::default(),
                },
            )?;
            Ok(serde_json::to_value(plan)?)
        }
        "intel_report" => {
            let rules = match s(args, "rules_json") {
                Some(j) => Rules::parse(&j)?,
                None => Rules::default(),
            };
            let r = analyze(
                &registry,
                &IntelRequest {
                    workspace,
                    project: s(args, "project"),
                    source: s(args, "source"),
                    rules,
                    changed_paths: list(args, "changed_paths"),
                    drift_baseline: s(args, "baseline"),
                },
            )?;
            Ok(serde_json::to_value(r)?)
        }
        "list_snapshots" => {
            let st = store(&registry, &workspace)?;
            let ws = registry.resolve_workspace(&workspace)?;
            let src = s(args, "source")
                .map(|x| registry.resolve_source(&ws.id, &x).map(|v| v.id))
                .transpose()?;
            let rows: Vec<Value> = st
                .snapshot_list(src.as_deref())?
                .iter()
                .map(|i| json!({"id": i.id, "source_id": i.source_id, "label": i.label, "revision": i.revision,
                    "generation": i.generation, "files": i.file_count, "stale_files": i.stale_files,
                    "partial": i.partial(), "pinned": i.pinned, "created_at": i.created_at}))
                .collect();
            Ok(json!({"snapshots": rows}))
        }
        "query_snapshot" => {
            let st = store(&registry, &workspace)?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30);
            let snap = s(args, "snapshot").ok_or_else(|| anyhow!("snapshot required"))?;
            let q = s(args, "query").ok_or_else(|| anyhow!("query required"))?;
            Ok(serde_json::to_value(query_snapshot(
                &st,
                &snap,
                &q,
                usize::try_from(limit)?,
            )?)?)
        }
        "diff_snapshots" => {
            let st = store(&registry, &workspace)?;
            let (a, b) = (
                s(args, "from").ok_or_else(|| anyhow!("from required"))?,
                s(args, "to").ok_or_else(|| anyhow!("to required"))?,
            );
            let d = st.snapshot_diff(&a, &b)?;
            Ok(json!({"counts": d.counts, "truncated": d.truncated,
                "files_added": d.files_added, "files_removed": d.files_removed, "files_changed": d.files_changed,
                "nodes_added": d.nodes_added, "nodes_removed": d.nodes_removed, "nodes_changed": d.nodes_changed,
                "edges_added": d.edges_added, "edges_removed": d.edges_removed}))
        }
        other => Err(anyhow!("unknown tool `{other}`")),
    }
}
