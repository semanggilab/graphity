//! `snapshot` commands (T2.04): immutable, content-addressed history of a source.
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use groundgraph_store::registry::Registry;
use groundgraph_store::Store;

#[derive(Debug, clap::Args)]
pub struct SnapshotArgs {
    #[command(subcommand)]
    pub action: SnapshotAction,
}

#[derive(Debug, clap::Subcommand)]
pub enum SnapshotAction {
    /// Capture the current indexed state of a source under an immutable label.
    Create { #[arg(long)] workspace: String, #[arg(long)] source: String, #[arg(long)] label: String, #[arg(long)] revision: Option<String>, #[arg(long)] registry: Option<PathBuf> },
    List { #[arg(long)] workspace: String, #[arg(long)] source: Option<String>, #[arg(long)] registry: Option<PathBuf> },
    /// Compare two snapshots of the same source.
    Diff { #[arg(long)] workspace: String, from: String, to: String, #[arg(long)] registry: Option<PathBuf> },
    /// Query the graph as it was at a snapshot.
    Query { #[arg(long)] workspace: String, #[arg(long)] snapshot: String, #[arg(long, default_value_t = 30)] limit: usize, #[arg(long)] registry: Option<PathBuf>, query: String },
    Pin { #[arg(long)] workspace: String, snapshot: String, #[arg(long)] registry: Option<PathBuf> },
    Unpin { #[arg(long)] workspace: String, snapshot: String, #[arg(long)] registry: Option<PathBuf> },
    /// Delete one unpinned snapshot (requires --yes).
    Delete { #[arg(long)] workspace: String, snapshot: String, #[arg(long)] yes: bool, #[arg(long)] registry: Option<PathBuf> },
    /// Keep pinned snapshots and the newest N per source; delete the rest and unreferenced blobs.
    Gc { #[arg(long)] workspace: String, #[arg(long, default_value_t = 5)] keep_last: usize, #[arg(long)] yes: bool, #[arg(long)] registry: Option<PathBuf> },
}

fn info_json(i: &groundgraph_store::SnapshotInfo) -> serde_json::Value {
    serde_json::json!({
        "id": i.id, "source_id": i.source_id, "label": i.label, "revision": i.revision,
        "generation": i.generation, "files": i.file_count, "stale_files": i.stale_files,
        "partial": i.partial(), "pinned": i.pinned, "created_at": i.created_at,
        "manifest_hash": i.manifest_hash,
    })
}

fn open(workspace: &str, registry: Option<PathBuf>) -> Result<(Registry, groundgraph_store::registry::Workspace, Store)> {
    let path = match registry {
        Some(p) => p,
        None => super::ingest::default_registry()?,
    };
    let reg = Registry::open(&path)?;
    let ws = reg.resolve_workspace(workspace)?;
    let mut store = Store::open(reg.workspace_db_path_checked(&ws)?)?;
    store.migrate()?;
    Ok((reg, ws, store))
}

pub fn run(action: SnapshotAction) -> Result<()> {
    let out = match action {
        SnapshotAction::Create { workspace, source, label, revision, registry } => {
            let (reg, ws, mut store) = open(&workspace, registry)?;
            let src = reg.resolve_source(&ws.id, &source)?;
            // A view's label is its natural revision when none is given.
            let rev = match revision {
                Some(r) => Some(r),
                None => reg.view_of(&src.id)?.map(|v| v.label),
            };
            info_json(&store.snapshot_create(&src.id, &label, rev.as_deref())?)
        }
        SnapshotAction::List { workspace, source, registry } => {
            let (reg, ws, store) = open(&workspace, registry)?;
            let id = source.map(|s| reg.resolve_source(&ws.id, &s).map(|x| x.id)).transpose()?;
            serde_json::Value::Array(store.snapshot_list(id.as_deref())?.iter().map(info_json).collect())
        }
        SnapshotAction::Diff { workspace, from, to, registry } => {
            let (_r, _w, store) = open(&workspace, registry)?;
            let d = store.snapshot_diff(&from, &to)?;
            serde_json::json!({
                "from": from, "to": to, "counts": d.counts, "truncated": d.truncated,
                "files_added": d.files_added, "files_removed": d.files_removed, "files_changed": d.files_changed,
                "nodes_added": d.nodes_added, "nodes_removed": d.nodes_removed, "nodes_changed": d.nodes_changed,
                "edges_added": d.edges_added, "edges_removed": d.edges_removed,
            })
        }
        SnapshotAction::Query { workspace, snapshot, limit, registry, query } => {
            let (_r, _w, store) = open(&workspace, registry)?;
            serde_json::to_value(groundgraph_engine::history::query_snapshot(&store, &snapshot, &query, limit)?)?
        }
        SnapshotAction::Pin { workspace, snapshot, registry } => {
            let (_r, _w, mut store) = open(&workspace, registry)?;
            info_json(&store.snapshot_pin(&snapshot, true)?)
        }
        SnapshotAction::Unpin { workspace, snapshot, registry } => {
            let (_r, _w, mut store) = open(&workspace, registry)?;
            info_json(&store.snapshot_pin(&snapshot, false)?)
        }
        SnapshotAction::Delete { workspace, snapshot, yes, registry } => {
            if !yes {
                return Err(anyhow!("snapshot delete is destructive; pass --yes"));
            }
            let (_r, _w, mut store) = open(&workspace, registry)?;
            store.snapshot_delete(&snapshot)?;
            serde_json::json!({"deleted": snapshot, "note": "run `snapshot gc --yes` to reclaim unreferenced blobs"})
        }
        SnapshotAction::Gc { workspace, keep_last, yes, registry } => {
            if !yes {
                return Err(anyhow!("snapshot gc deletes history; pass --yes"));
            }
            let (_r, _w, mut store) = open(&workspace, registry)?;
            let r = store.snapshot_gc(keep_last)?;
            serde_json::json!({"snapshots_deleted": r.snapshots_deleted, "blobs_deleted": r.blobs_deleted, "kept_per_source": keep_last})
        }
    };
    println!("{out}");
    Ok(())
}
