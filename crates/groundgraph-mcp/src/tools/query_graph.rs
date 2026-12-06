//! Workspace-bound Graphity search; the registry is selected by server process
//! configuration, never by an untrusted tool argument.
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use groundgraph_engine::workspace_query::{query_workspace, QueryRequest};
use groundgraph_store::registry::Registry;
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
            "cursor": {"type": "string", "maxLength": 512}
        }), &["workspace", "query"]),
    }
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
    let home = match std::env::var_os("GRAPHITY_HOME") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set"))?)
            .join(".graphity"),
    };
    let path = home.join("registry.sqlite");
    if !path.is_file() {
        return Err(anyhow!("workspace registry does not exist"));
    }
    let registry = Registry::open(path)?;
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
    if let Some(limit) = args.get("limit") {
        request.limit = usize::try_from(limit.as_u64().ok_or_else(|| anyhow!("invalid limit"))?)?;
    }
    if let Some(depth) = args.get("max_depth") {
        request.max_depth =
            usize::try_from(depth.as_u64().ok_or_else(|| anyhow!("invalid depth"))?)?;
    }
    Ok(serde_json::to_value(query_workspace(&registry, &request)?)?)
}
