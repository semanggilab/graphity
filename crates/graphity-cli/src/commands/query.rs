//! Workspace query CLI: JSON includes explicit freshness and coverage state.
use std::path::PathBuf;

use anyhow::Result;
use groundgraph_engine::workspace_query::{query_workspace, InvalidQuery, QueryRequest};
use groundgraph_store::registry::{Registry, RegistryError};

pub fn run(request: &QueryRequest, registry: Option<PathBuf>) -> Result<u8> {
    let path = match registry {
        Some(path) => path,
        None => super::ingest::default_registry()?,
    };
    if !path.is_file() {
        return Err(crate::exit_code::UserError("workspace registry does not exist".into()).into());
    }
    let registry = Registry::open_read_only(path)?;
    let response = query_workspace(&registry, request).map_err(|err| {
        if err.downcast_ref::<InvalidQuery>().is_some()
            || matches!(
                err.downcast_ref::<RegistryError>(),
                Some(RegistryError::NotFound { .. } | RegistryError::Invalid { .. })
            )
        {
            anyhow::Error::new(crate::exit_code::UserError(err.to_string()))
        } else {
            err
        }
    })?;
    println!("{}", serde_json::to_string(&response)?);
    Ok(if response.partial { 4 } else { 0 })
}
