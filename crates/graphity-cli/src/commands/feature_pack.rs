//! `graphity feature-pack` — one-click feature slice export (P24 gap #7).
//!
//! Bundles everything an agent needs to re-implement one feature into a single
//! self-contained document: in-scope symbols + behavioural facts, the edges
//! among them (and external callees), constants, the data contract, and test
//! suggestions — all filtered to the selected scope.
//!
//! ```text
//! graphity feature-pack --path lib/alarm           # everything under a dir
//! graphity feature-pack --requirement REQ-ALARM    # files a requirement touches
//! graphity feature-pack --path lib/alarm --format text   # human summary
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::feature_pack::{
    build_feature_pack, FeaturePack, FeaturePackOptions, FeaturePackSelector,
};

use crate::exit_code::bail_user;

#[derive(Debug, Clone)]
pub struct FeaturePackRunArgs {
    pub repo_root: PathBuf,
    pub path: Option<String>,
    pub requirement: Option<String>,
    pub max_evidence: usize,
    pub text: bool,
}

pub fn run(args: FeaturePackRunArgs) -> Result<()> {
    let selector = match (args.path, args.requirement) {
        (Some(p), None) => FeaturePackSelector::Path(p),
        (None, Some(r)) => FeaturePackSelector::Requirement(r),
        // exit 2: user input — selectors are mutually exclusive / required.
        (Some(_), Some(_)) => bail_user!("--path and --requirement are mutually exclusive"),
        (None, None) => bail_user!("pass --path <prefix> or --requirement <requirement-id>"),
    };
    let pack = build_feature_pack(FeaturePackOptions {
        repo_root: args.repo_root,
        selector,
        max_evidence_per_symbol: args.max_evidence,
    })
    .context("building the feature slice pack")?;
    if args.text {
        print_human(&pack);
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&pack).context("serializing the feature slice pack")?
        );
    }
    Ok(())
}

fn print_human(pack: &FeaturePack) {
    println!("Graphity feature slice pack (schema v{})", pack.schema_version);
    println!("focus: {}", pack.focus);
    let s = &pack.stats;
    println!(
        "files {} · symbols {} (pure {} / mixed {}) · internal edges {} · external dependency edges {}",
        s.files, s.symbols, s.pure_symbols, s.impure_symbols, s.edges_internal, s.edges_external,
    );
    println!(
        "constants {} · tables {} · JSON keys {} · test suggestions {}",
        s.constants, s.tables, s.json_keys, s.test_suggestions,
    );
    println!();

    println!("files:");
    for f in &pack.files {
        println!("  - {f}");
    }
    println!();

    println!("symbols (behavior facts):");
    for sym in &pack.symbols {
        let loc = match sym.line_range {
            Some((a, b)) => format!(":{a}-{b}"),
            None => String::new(),
        };
        let name = sym.name.clone().unwrap_or_else(|| sym.id.clone());
        println!(
            "  - {name} [{}] branches{} comparisons{} nulls{} throws{} loops{} awaits{}",
            purity_str(sym.purity),
            sym.counts.branches,
            sym.counts.comparisons,
            sym.counts.null_checks,
            sym.counts.throws,
            sym.counts.loops,
            sym.counts.awaits,
        );
        if !loc.is_empty() {
            if let Some(p) = &sym.path {
                println!("      {p}{loc}");
            }
        }
    }
    println!();

    if !pack.edges.is_empty() {
        println!("dependency edges (external dependencies marked with ->):");
        for e in &pack.edges {
            let marker = if e.in_scope { "  " } else { "→ " };
            println!("  {marker}{} --{}-> {}", e.from, e.kind, e.to);
        }
        println!();
    }

    if !pack.constants.is_empty() {
        println!("constants (by occurrence count):");
        for c in pack.constants.iter().take(40) {
            println!("  - {} ({}) ×{}", c.value, c.kind.as_str(), c.occurrences);
        }
        println!();
    }

    if !pack.tables.is_empty() {
        println!("persisted tables:");
        for t in &pack.tables {
            let cols: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
            println!("  - {} ({})", t.name, cols.join(", "));
        }
        println!();
    }

    if !pack.json_keys.is_empty() {
        println!("JSON keys:");
        for k in pack.json_keys.iter().take(40) {
            let def = if k.defaults.is_empty() {
                String::new()
            } else {
                format!("  defaults {}", k.defaults.join(" | "))
            };
            println!("  - {} ×{}{}", k.key, k.occurrences, def);
        }
        println!();
    }

    if !pack.test_suggestions.is_empty() {
        println!("test suggestions (priority descending):");
        for item in &pack.test_suggestions {
            let name = item.name.clone().unwrap_or_else(|| item.id.clone());
            println!("  - {name} [priority {}]", item.priority);
            for sug in &item.suggestions {
                println!("      [{}] {}", sug.kind.as_str(), sug.message);
            }
        }
    }
}

fn purity_str(p: graphity_engine::symbol_facts::Purity) -> &'static str {
    use graphity_engine::symbol_facts::Purity;
    match p {
        Purity::Pure => "pure",
        Purity::Impure => "impure",
        Purity::Unknown => "unknown",
    }
}
