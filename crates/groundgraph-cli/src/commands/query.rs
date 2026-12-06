//! Workspace query CLI: JSON includes explicit freshness and coverage state.
use std::path::PathBuf;

use anyhow::Result;
use groundgraph_engine::workspace_query::{query_workspace, QueryRequest};
use groundgraph_store::registry::Registry;

pub fn run(request: &QueryRequest, registry: Option<PathBuf>) -> Result<u8> {
    let path = match registry {
        Some(path) => path,
        None => super::ingest::default_registry()?,
    };
    if !path.is_file() {
        anyhow::bail!("workspace registry does not exist");
    }
    let registry = Registry::open(path)?;
    let response = query_workspace(&registry, request)?;
    println!("{}", serde_json::to_string(&response)?);
    Ok(if response.partial { 4 } else { 0 })
}
