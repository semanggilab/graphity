use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use super::object_schema;
use crate::protocol::ToolDescriptor;

pub fn descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "install_skill",
        description: "Install the bundled skill for one local agent. Requires GRAPHITY_MCP_ALLOW_SKILL_INSTALL=1 on the server. Existing custom skills are preserved.",
        input_schema: object_schema(json!({
            "agent": {"type":"string", "enum":["agents", "codex", "claude", "kilo", "opencode"]},
            "dry_run": {"type":"boolean"}
        }), &["agent"]),
    }
}

pub fn call(args: &Value) -> Result<Value> {
    if std::env::var_os("GRAPHITY_MCP_ALLOW_SKILL_INSTALL").as_deref()
        != Some(std::ffi::OsStr::new("1"))
    {
        return Err(anyhow!("MCP skill installation authority is not enabled"));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set"))?;
    let agent = args
        .get("agent")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("agent required"))?;
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let path = graphity_engine::skill_install::install_skill(
        std::path::Path::new(&home),
        agent,
        true,
        dry_run,
    )?;
    Ok(json!({"agent": agent, "path": path, "dry_run": dry_run}))
}
