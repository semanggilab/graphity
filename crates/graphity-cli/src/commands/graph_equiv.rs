//! `graphity graph-equiv` — graph structure comparison (P24+).
//!
//! Scopes the *same business slice* in two prebuilt graph databases (e.g.
//! Java source ↔ Go rewrite) and emits a quantified structural comparison:
//! node counts (by kind / family), internal edge counts, and name coverage.
//! The JSON output is meant to be fed to an AI to walk the subgraph and audit
//! each divergence.
//!
//! ```text
//! graphity graph-equiv --source-db java/.groundgraph/graph.db \
//!                       --target-db go/.groundgraph/graph.db \
//!                       --source-scope 'rcmtm-cloud-craft/**' \
//!                       --target-scope 'internal/craft/**' --ignore-case
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::graph_equiv::{
    analyze_graph_equiv, GraphEquivOptions, GraphEquivReport, SideNodeCounts,
};

#[derive(Debug, Clone)]
pub struct GraphEquivRunArgs {
    pub source_db: PathBuf,
    pub target_db: PathBuf,
    pub source_scope: Vec<String>,
    pub target_scope: Vec<String>,
    pub callables_only: bool,
    pub ignore_case: bool,
    pub normalize_names: bool,
    pub include_generated: bool,
    pub include_tests: bool,
    pub max: usize,
    pub json: bool,
}

pub fn run(args: GraphEquivRunArgs) -> Result<()> {
    let report = analyze_graph_equiv(GraphEquivOptions {
        source_db: args.source_db,
        target_db: args.target_db,
        source_scope: args.source_scope,
        target_scope: args.target_scope,
        include_types: !args.callables_only,
        include_tables: true,
        ignore_case: args.ignore_case,
        normalize_names: args.normalize_names,
        skip_generated: !args.include_generated,
        skip_tests: !args.include_tests,
        max_items: args.max,
    })
    .context("computing graph structure comparison")?;

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serializing graph structure comparison report")?
        );
    } else {
        print_human(&report);
    }
    Ok(())
}

fn scope_label(scope: &[String]) -> String {
    if scope.is_empty() {
        "<whole graph>".to_string()
    } else {
        scope.join(", ")
    }
}

fn fam(counts: &SideNodeCounts, family: &str) -> usize {
    counts.by_family.get(family).copied().unwrap_or(0)
}

fn print_human(report: &GraphEquivReport) {
    println!("compares structure and names only; business-behaviour equivalence is NOT verified and this is not migration acceptance.");
    let n = &report.nodes;
    let m = &report.metrics;
    println!("Graphity graph structure comparison (schema v{})", report.schema_version);
    println!("source slice: {}", scope_label(&report.source_scope));
    println!("target slice: {}", scope_label(&report.target_scope));
    println!();
    println!(
        "nodes   source {} (callable {} / type {})  ·  target {} (callable {} / type {})",
        n.source.total,
        fam(&n.source, "callable"),
        fam(&n.source, "type"),
        n.target.total,
        fam(&n.target, "callable"),
        fam(&n.target, "type"),
    );
    println!(
        "internal edges  source {}  ·  target {}",
        m.edge_internal_source, m.edge_internal_target,
    );
    let names = &report.names;
    println!(
        "names  source dedup {} · target dedup {} · matched {} · missing {} · target-only {} · coverage {:.1}%",
        names.source_distinct,
        names.target_distinct,
        names.ported,
        names.missing,
        names.extra,
        names.coverage * 100.0,
    );

    // Node-kind distribution (union of both sides).
    let mut kinds: Vec<&String> = n
        .source
        .by_kind
        .keys()
        .chain(n.target.by_kind.keys())
        .collect();
    kinds.sort();
    kinds.dedup();
    if !kinds.is_empty() {
        println!();
        println!("== node kind distribution (source / target) ==");
        for k in kinds {
            let s = n.source.by_kind.get(k).copied().unwrap_or(0);
            let t = n.target.by_kind.get(k).copied().unwrap_or(0);
            println!("  {k:<24} {s:>4} / {t:<4}");
        }
    }

    // Internal-edge distribution.
    let e = &report.edges;
    let mut ekinds: Vec<&String> = e
        .source
        .by_kind
        .keys()
        .chain(e.target.by_kind.keys())
        .collect();
    ekinds.sort();
    ekinds.dedup();
    if !ekinds.is_empty() {
        println!();
        println!("== internal edge distribution (source / target) ==");
        for k in ekinds {
            let s = e.source.by_kind.get(k).copied().unwrap_or(0);
            let t = e.target.by_kind.get(k).copied().unwrap_or(0);
            println!("  {k:<24} {s:>4} / {t:<4}");
        }
    }

    // Data-contract evidence: tables + columns.
    let tbl = &report.tables;
    if tbl.source_tables > 0 || tbl.target_tables > 0 {
        println!();
        println!(
            "== data-contract (table schema) evidence — tables source {} / target {}, matched {}, column coverage {:.1}% ==",
            tbl.source_tables,
            tbl.target_tables,
            tbl.matched_tables.len(),
            tbl.column_coverage * 100.0,
        );
        for pt in &tbl.per_table {
            println!(
                "  {:<24} columns source {} / target {} · matched {} · coverage {:.0}%{}",
                pt.table,
                pt.source_columns,
                pt.target_columns,
                pt.matched_columns,
                pt.coverage * 100.0,
                if pt.missing_columns.is_empty() {
                    String::new()
                } else {
                    format!(" · missing columns: {}", pt.missing_columns.join(", "))
                },
            );
        }
        for t in &tbl.missing_tables {
            println!("  - missing tables (source only): {t}");
        }
        for t in &tbl.extra_tables {
            println!("  + target-only tables: {t}");
        }
    }

    if !names.missing_names.is_empty() {
        println!();
        println!("== missing (source has, target lacks) ==");
        for name in &names.missing_names {
            println!("- {name}");
        }
    }
    if !names.extra_names.is_empty() {
        println!();
        println!("== target-only (absent from source) ==");
        for name in &names.extra_names {
            println!("+ {name}");
        }
    }
}
