//! `graphity route-coverage` — HTTP route porting coverage (P26).
//!
//! Diffs two prebuilt graph databases by **normalized route path** to show
//! which routes the client consumes that the rewritten server already serves,
//! and which are still missing — the API-surface counterpart of
//! `port-coverage` (which diffs symbol names).
//!
//! ```text
//! graphity route-coverage --source-db client/.groundgraph/graph.db \
//!                          --target-db server/.groundgraph/graph.db
//! graphity route-coverage --source-db a.db --target-db b.db --include-extra --json
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::route_coverage::{
    analyze_route_coverage, RouteCoverageOptions, RouteCoverageReport,
};

#[derive(Debug, Clone)]
pub struct RouteCoverageRunArgs {
    pub source_db: PathBuf,
    pub target_db: PathBuf,
    pub suffix_segments: usize,
    pub include_extra: bool,
    pub exclude: Vec<String>,
    pub max: usize,
    pub json: bool,
}

pub fn run(args: RouteCoverageRunArgs) -> Result<()> {
    let report = analyze_route_coverage(RouteCoverageOptions {
        source_db: args.source_db,
        target_db: args.target_db,
        suffix_segments: args.suffix_segments,
        include_extra: args.include_extra,
        exclude: args.exclude,
        max_items: args.max,
    })
    .context("computing route port coverage")?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serializing the route coverage ledger")?
        );
    } else {
        print_human(&report);
    }
    Ok(())
}

fn print_human(report: &RouteCoverageReport) {
    let s = &report.stats;
    println!(
        "Graphity route port coverage ledger (schema v{} · match key = last {} segments)",
        report.schema_version, report.suffix_segments,
    );
    println!(
        "consumer routes {} (deduped endpoints {}) · server routes {} (deduped endpoints {})",
        s.source_routes, s.source_distinct_keys, s.target_routes, s.target_distinct_keys,
    );
    println!(
        "served {} · missing {} · server-only {} · coverage {:.1}%",
        s.ported_keys,
        s.missing_keys,
        s.extra_keys,
        s.coverage * 100.0,
    );

    if !report.by_service.is_empty() {
        println!();
        println!("== coverage by service (lowest coverage first) ==");
        for svc in &report.by_service {
            println!(
                "{:>5.1}%  {}/{}  {}",
                svc.coverage * 100.0,
                svc.ported,
                svc.total,
                if svc.service.is_empty() {
                    "(no prefix)"
                } else {
                    &svc.service
                },
            );
        }
    }

    if !report.missing.is_empty() {
        println!();
        println!("== still-missing consumer routes (porting backlog) ==");
        for m in &report.missing {
            println!("- {}", m.path);
        }
    }

    if !report.extra.is_empty() {
        println!();
        println!("== server-only routes (no consumer) ==");
        for e in &report.extra {
            println!("+ {}", e.path);
        }
    }
}
