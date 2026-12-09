//! `graphity graph-diff` — P19 graph snapshot diff.

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::graph_diff::{diff_graphs, GraphDiff, GraphDiffOptions};

use super::output::TextJsonFormat;

#[derive(Debug, Clone)]
pub struct GraphDiffRunArgs {
    pub base_db: PathBuf,
    pub head_db: PathBuf,
    /// Optional repo root for the base snapshot. When both
    /// `base_repo_root` and `head_repo_root` are supplied, graph-diff
    /// also reports candidate added / removed / status-changed
    /// pulled from `.groundgraph/candidates/business_logic.yaml`.
    pub base_repo_root: Option<PathBuf>,
    pub head_repo_root: Option<PathBuf>,
    pub format: TextJsonFormat,
}

pub fn run(args: GraphDiffRunArgs) -> Result<()> {
    let report = diff_graphs(GraphDiffOptions {
        base_db: args.base_db,
        head_db: args.head_db,
        base_repo_root: args.base_repo_root,
        head_repo_root: args.head_repo_root,
    })
    .context("computing graph diff")?;
    match args.format {
        TextJsonFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serialising graph diff")?
        ),
        TextJsonFormat::Text => print_text(&report),
    }
    Ok(())
}

fn print_text(r: &GraphDiff) {
    println!("Graphity graph-diff");
    println!(
        "base: {} nodes / {} edges -> head: {} nodes / {} edges",
        r.stats.base_nodes, r.stats.base_edges, r.stats.head_nodes, r.stats.head_edges
    );
    println!(
        "  + nodes {} · - nodes {} · kind changes {}",
        r.stats.nodes_added, r.stats.nodes_removed, r.stats.nodes_kind_changed
    );
    println!(
        "  + edges {} · - edges {} · state changes {}",
        r.stats.edges_added, r.stats.edges_removed, r.stats.edges_status_changed
    );
    if !r.nodes_added.is_empty() {
        println!("\nadded nodes:");
        for n in &r.nodes_added {
            println!(
                "  + {:18} {}  {}",
                n.kind,
                n.label,
                n.path.clone().unwrap_or_default()
            );
        }
    }
    if !r.nodes_removed.is_empty() {
        println!("\nremoved nodes:");
        for n in &r.nodes_removed {
            println!(
                "  - {:18} {}  {}",
                n.kind,
                n.label,
                n.path.clone().unwrap_or_default()
            );
        }
    }
    if !r.nodes_kind_changed.is_empty() {
        println!("\nnode kind changes:");
        for c in &r.nodes_kind_changed {
            println!("  ! {}  {} → {}", c.id, c.from_kind, c.to_kind);
        }
    }
    if !r.edges_status_changed.is_empty() {
        println!("\nedge state changes:");
        for c in &r.edges_status_changed {
            println!(
                "  ! {kind:18} {id}  {from} → {to}",
                kind = c.kind,
                id = c.id,
                from = c.from_status,
                to = c.to_status
            );
        }
    }
    if r.stats.base_candidates + r.stats.head_candidates > 0
        || !r.candidates_added.is_empty()
        || !r.candidates_removed.is_empty()
        || !r.candidates_status_changed.is_empty()
    {
        println!(
            "\nbusiness candidates (.groundgraph/candidates/business_logic.yaml): base {} -> head {} (+{} / -{} / state {})",
            r.stats.base_candidates,
            r.stats.head_candidates,
            r.stats.candidates_added,
            r.stats.candidates_removed,
            r.stats.candidates_status_changed,
        );
        for c in &r.candidates_added {
            println!("  + {:18} {}  status={}", c.id, c.name, c.status);
        }
        for c in &r.candidates_removed {
            println!("  - {:18} {}  status={}", c.id, c.name, c.status);
        }
        for c in &r.candidates_status_changed {
            println!(
                "  ! {:18} {}  {} → {}",
                c.id, c.name, c.from_status, c.to_status
            );
        }
    }
    println!();
    println!("note: attach this report to the PR description - reviewers can see the true delta of the confirmed graph at a glance.");
}
