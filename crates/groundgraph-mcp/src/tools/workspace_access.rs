//! Scoped Graphity status and relationship access.
use anyhow::{anyhow, Result};
use groundgraph_engine::workspace_query::{
    get_source_evidence, impact_analysis, query_workspace, workspace_stats, workspace_status,
    QueryRequest,
};
use serde_json::{json, Value};

use super::{graphity_registry, object_schema};
use crate::protocol::ToolDescriptor;

pub fn relationships_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "get_relationships",
        description: "Get bounded relationships for an authorized node in one workspace.",
        input_schema: object_schema(
            json!({
                "workspace": {"type":"string", "minLength":1}, "node_id": {"type":"string", "minLength":1},
                "project": {"type":"string", "minLength":1}, "source": {"type":"string", "minLength":1},
                "max_depth": {"type":"integer", "minimum":0, "maximum":3}
            }),
            &["workspace", "node_id"],
        ),
    }
}
pub fn status_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "get_index_status",
        description: "Get generation, freshness, and coverage warnings for one workspace scope.",
        input_schema: object_schema(
            json!({
                "workspace": {"type":"string", "minLength":1}, "project": {"type":"string", "minLength":1},
                "source": {"type":"string", "minLength":1}
            }),
            &["workspace"],
        ),
    }
}
pub fn stats_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "get_graph_stats",
        description:
            "Count nodes, scoped relationships, and evidence in one authorized workspace scope.",
        input_schema: object_schema(
            json!({
                "workspace": {"type":"string", "minLength":1}, "project": {"type":"string", "minLength":1},
                "source": {"type":"string", "minLength":1}
            }),
            &["workspace"],
        ),
    }
}
pub fn evidence_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "get_source_evidence",
        description: "Get a scoped evidence locator without returning source content.",
        input_schema: object_schema(
            json!({
                "workspace": {"type":"string", "minLength":1}, "evidence_id": {"type":"string", "minLength":1},
                "project": {"type":"string", "minLength":1}, "source": {"type":"string", "minLength":1}
            }),
            &["workspace", "evidence_id"],
        ),
    }
}
pub fn impact_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "impact_analysis",
        description: "Find changed nodes and linked candidates up to three hops; results are partial and do not prove test or implementation status.",
        input_schema: object_schema(json!({
            "workspace": {"type":"string", "minLength":1},
            "paths": {"type":"array", "minItems":1, "maxItems":100, "items":{"type":"string", "minLength":1, "maxLength":4096}},
            "project": {"type":"string", "minLength":1}, "source": {"type":"string", "minLength":1}
        }), &["workspace", "paths"]),
    }
}
pub fn call(name: &str, args: &Value) -> Result<Value> {
    let workspace = args
        .get("workspace")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("workspace required"))?;
    let project = args.get("project").and_then(Value::as_str);
    let source = args.get("source").and_then(Value::as_str);
    let registry = graphity_registry()?;
    match name {
        "impact_analysis" => {
            let paths = args
                .get("paths")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("paths required"))?
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| anyhow!("invalid path"))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(serde_json::to_value(impact_analysis(
                &registry, workspace, project, source, &paths,
            )?)?)
        }
        "get_source_evidence" => {
            let id = args
                .get("evidence_id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("evidence_id required"))?;
            Ok(serde_json::to_value(get_source_evidence(
                &registry, workspace, project, source, id,
            )?)?)
        }
        "get_graph_stats" => Ok(serde_json::to_value(workspace_stats(
            &registry, workspace, project, source,
        )?)?),
        "get_index_status" => Ok(serde_json::to_value(workspace_status(
            &registry, workspace, project, source,
        )?)?),
        "get_relationships" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("node_id required"))?;
            let mut request = QueryRequest::new(workspace, node_id);
            request.project = project.map(str::to_owned);
            request.source = source.map(str::to_owned);
            request.limit = 1;
            request.max_depth = match args.get("max_depth") {
                Some(v) => super::bounded_integer(v, 3)?,
                None => 1,
            };
            let mut response = query_workspace(&registry, &request)?;
            if response
                .results
                .first()
                .is_none_or(|node| node.node_id != node_id)
            {
                response.results.clear();
                response.edges.clear();
                response.next_cursor = None;
            }
            Ok(serde_json::to_value(response)?)
        }
        _ => Err(anyhow!("unknown workspace tool")),
    }
}
