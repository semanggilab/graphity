//! Workspace-bound Graphity search; the registry is selected by server process
//! configuration, never by an untrusted tool argument.
use anyhow::{anyhow, Result};
use groundgraph_engine::workspace_query::{query_workspace, QueryRequest};
use serde_json::{json, Value};

use super::object_schema;
use crate::protocol::ToolDescriptor;

pub fn descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "query_graph",
        description: "Search one registered workspace with optional project and source filters. Results include freshness and coverage warnings.",
        input_schema: object_schema(json!({
            "workspace": {"type": "string", "minLength": 1},
            "query": {"type": "string", "minLength": 1},
            "project": {"type": "string", "minLength": 1},
            "source": {"type": "string", "minLength": 1},
            "limit": {"type": "integer", "minimum": 1, "maximum": 100},
            "max_depth": {"type": "integer", "minimum": 0, "maximum": 3},
            "cursor": {"type": "string", "maxLength": 512},
            "verify_freshness": {"type": "boolean"}
        }), &["workspace", "query"]),
    }
}

pub fn search_descriptor() -> ToolDescriptor {
    let mut descriptor = descriptor();
    descriptor.name = "search_nodes";
    descriptor.description =
        "Search scoped graph nodes with the same bounded query contract as query_graph.";
    descriptor
}

pub fn call(args: &Value) -> Result<Value> {
    let workspace = args
        .get("workspace")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("workspace required"))?;
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("query required"))?;
    let registry = super::graphity_registry()?;
    let mut request = QueryRequest::new(workspace, query);
    request.project = args
        .get("project")
        .and_then(Value::as_str)
        .map(str::to_owned);
    request.source = args
        .get("source")
        .and_then(Value::as_str)
        .map(str::to_owned);
    request.cursor = args
        .get("cursor")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(value) = args.get("verify_freshness") {
        request.verify_freshness = value
            .as_bool()
            .ok_or_else(|| anyhow!("verify_freshness must be a boolean"))?;
    }
    if let Some(limit) = args.get("limit") {
        request.limit = super::bounded_integer(limit, 100)?;
    }
    if let Some(depth) = args.get("max_depth") {
        request.max_depth = super::bounded_integer(depth, 3)?;
    }
    Ok(serde_json::to_value(query_workspace(&registry, &request)?)?)
}
