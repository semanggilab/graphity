//! Bounded read-only registry listings for the server's local principal.
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use super::{graphity_registry, object_schema};
use crate::protocol::ToolDescriptor;

pub fn workspaces_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "list_workspaces",
        description: "List workspaces visible to the server's local principal.",
        input_schema: object_schema(json!({}), &[]),
    }
}
pub fn projects_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "list_projects",
        description: "List projects in one workspace.",
        input_schema: object_schema(
            json!({"workspace": {"type":"string", "minLength":1}}),
            &["workspace"],
        ),
    }
}
pub fn sources_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "list_sources",
        description:
            "List sources in one workspace, optionally limited to a project and shared sources.",
        input_schema: object_schema(
            json!({"workspace": {"type":"string", "minLength":1}, "project": {"type":"string", "minLength":1}}),
            &["workspace"],
        ),
    }
}

pub fn call(name: &str, args: &Value) -> Result<Value> {
    let registry = graphity_registry()?;
    match name {
        "list_workspaces" => {
            let mut rows = registry.list_workspaces_bounded()?;
            let truncated = rows.len() > 1000;
            rows.truncate(1000);
            Ok(
                json!({"workspaces": rows.into_iter().map(|w| json!({"id":w.id,"slug":w.slug,"name":w.name})).collect::<Vec<_>>(), "truncated":truncated}),
            )
        }
        "list_projects" => {
            let workspace = args
                .get("workspace")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("workspace required"))?;
            let ws = registry.resolve_workspace(workspace)?;
            let mut rows = registry.list_projects_bounded(&ws.id)?;
            let truncated = rows.len() > 1000;
            rows.truncate(1000);
            Ok(
                json!({"workspace_id":ws.id,"projects":rows.into_iter().map(|p| json!({"id":p.id,"slug":p.slug,"name":p.name})).collect::<Vec<_>>(),"truncated":truncated}),
            )
        }
        "list_sources" => {
            let workspace = args
                .get("workspace")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("workspace required"))?;
            let ws = registry.resolve_workspace(workspace)?;
            let project = args.get("project").and_then(Value::as_str);
            let mut rows = registry.list_sources_bounded(&ws.id, project)?;
            let truncated = rows.len() > 1000;
            rows.truncate(1000);
            let views: std::collections::HashMap<_, _> = registry
                .list_views(&ws.id, None)?
                .into_iter()
                .map(|(_, v)| (v.source_id.clone(), v))
                .collect();
            Ok(
                json!({"workspace_id":ws.id,"sources":rows.into_iter().map(|s| {
                    let view = views.get(&s.id).map(|v| json!({"base_source_id":v.base_source_id,"label":v.label,"kind":v.kind.as_str()}));
                    json!({"id":s.id,"slug":s.slug,"project_id":s.project_id,"kind":s.kind.as_str(),"enabled":s.enabled,"view":view})
                }).collect::<Vec<_>>(),"truncated":truncated}),
            )
        }
        _ => Err(anyhow!("unknown registry tool")),
    }
}
