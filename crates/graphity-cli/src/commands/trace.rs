//! `graphity trace` — endpoint -> whole graph: pull the **complete downstream chain**
//! (controller -> service -> impl -> mapper -> SQL -> table) of one endpoint/symbol in one shot.
//!
//! Unlike `search` (1-hop union) and `graph --view focus` (focus + descendants + 1 hop),
//! `trace` walks a bounded forward transitive closure over call/reference/persistence edges to answer
//! "which parts of the graph does this endpoint move, and which tables does it land in". The workhorse for porting / impact analysis.

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::trace::{run_trace, TraceOptions, TraceResult};

#[derive(Debug, Clone)]
pub struct TraceRunArgs {
    pub repo_root: PathBuf,
    pub query: String,
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_seeds: usize,
    pub include_noise: bool,
    pub json: bool,
}

/// Layer print order — data flows top to bottom.
const LAYER_ORDER: &[&str] = &[
    "route",
    "controller",
    "service",
    "service_impl",
    "mapper",
    "sql",
    "table",
    "other",
];

pub fn run(args: TraceRunArgs) -> Result<()> {
    let options = TraceOptions {
        repo_root: args.repo_root.clone(),
        query: args.query.clone(),
        max_nodes: args.max_nodes.max(1),
        max_depth: args.max_depth,
        max_seeds: args.max_seeds.max(1),
        include_noise: args.include_noise,
    };
    let result = run_trace(options).context("running trace")?;
    graphity_engine::stats::set_metric("trace_nodes", result.nodes.len() as i64);
    graphity_engine::stats::set_metric("trace_edges", result.edges.len() as i64);
    graphity_engine::stats::set_metric("trace_tables", result.tables.len() as i64);

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&result).context("serialising trace result")?
        );
    } else {
        print_human(&result);
    }
    Ok(())
}

fn print_human(r: &TraceResult) {
    println!("Graphity trace (endpoint -> whole graph)");
    println!("query: {}", r.query);
    if r.seeds.is_empty() {
        println!("\n(no hits: try another symbol name, or run `graphity index` first)");
        return;
    }
    println!("seeds: {}", r.seeds.len());
    for s in &r.seeds {
        println!("  • {s}");
    }
    println!(
        "\nchain size: nodes {} · edges {} · tables reached {}{}",
        r.nodes.len(),
        r.edges.len(),
        r.tables.len(),
        if r.truncated { " (truncated)" } else { "" }
    );

    println!("\n== layers ==");
    for layer in LAYER_ORDER {
        let count = r.layer_counts.get(*layer).copied().unwrap_or(0);
        if count == 0 {
            continue;
        }
        println!("  {layer:<13} {count}");
        for n in r.nodes.iter().filter(|n| &n.layer == layer).take(12) {
            let path = n.path.clone().unwrap_or_default();
            println!("      d{} {}  [{}]", n.depth, n.label, path);
        }
        let shown = r.nodes.iter().filter(|n| &n.layer == layer).count();
        if shown > 12 {
            println!("      … {} more", shown - 12);
        }
    }

    if !r.tables.is_empty() {
        println!("\n== tables finally reached ({}) ==", r.tables.len());
        println!("  {}", r.tables.join(", "));
    }
}
