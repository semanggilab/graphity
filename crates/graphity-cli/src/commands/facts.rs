//! `graphity facts` — behavioural fact extraction (P24 gap #1) and
//! `graphity purity` — node purity classification (P24 gap #6).
//!
//! ```text
//! graphity facts                      # branches/returns/compares + evidence lines
//! graphity facts --purity pure        # only pure callables (great seeds for tests)
//! graphity facts --json               # machine-readable for an agent
//! graphity purity                     # pure / impure / unknown census + reasons
//! ```
//!
//! Both render the same engine report; `purity` is a compact census view.

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::symbol_facts::{
    analyze_symbol_facts, Purity, SymbolFact, SymbolFactsOptions, SymbolFactsReport,
};

use crate::exit_code::bail_user;

#[derive(Debug, Clone)]
pub struct FactsRunArgs {
    pub repo_root: PathBuf,
    pub include_types: bool,
    pub purity: Option<Purity>,
    pub max: usize,
    pub max_evidence: usize,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct PurityRunArgs {
    pub repo_root: PathBuf,
    pub include_types: bool,
    pub only: Option<Purity>,
    pub json: bool,
}

pub fn parse_purity(s: &str) -> Result<Purity> {
    match s.to_ascii_lowercase().as_str() {
        "pure" => Ok(Purity::Pure),
        "impure" => Ok(Purity::Impure),
        "unknown" => Ok(Purity::Unknown),
        // exit 2: user input — unknown purity value.
        other => bail_user!("unknown purity value `{other}` (expected pure / impure / unknown)"),
    }
}

pub fn run_facts(args: FactsRunArgs) -> Result<()> {
    let report = analyze_symbol_facts(SymbolFactsOptions {
        repo_root: args.repo_root,
        include_types: args.include_types,
        purity_filter: args.purity,
        max_symbols: args.max,
        max_evidence_per_symbol: args.max_evidence,
    })
    .context("extracting behavior facts")?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serializing the behavior-facts report")?
        );
    } else {
        print_facts_human(&report);
    }
    Ok(())
}

pub fn run_purity(args: PurityRunArgs) -> Result<()> {
    let report = analyze_symbol_facts(SymbolFactsOptions {
        repo_root: args.repo_root,
        include_types: args.include_types,
        purity_filter: args.only,
        max_symbols: 0,
        max_evidence_per_symbol: 0,
    })
    .context("computing node purity")?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serializing the purity report")?
        );
    } else {
        print_purity_human(&report);
    }
    Ok(())
}

fn print_facts_human(report: &SymbolFactsReport) {
    println!("Graphity behavior facts (schema v{})", report.schema_version);
    println!(
        "analyzed {} · with source {} · pure {} · side effects {} · unknown {} · printed {}{}",
        report.stats.analyzed,
        report.stats.with_source,
        report.stats.pure,
        report.stats.impure,
        report.stats.unknown,
        report.stats.returned,
        if report.stats.truncated {
            "(truncated)"
        } else {
            ""
        },
    );
    println!();
    if report.facts.is_empty() {
        println!("(no symbols match the filters)");
        return;
    }
    for f in &report.facts {
        print_fact(f);
    }
}

fn print_fact(f: &SymbolFact) {
    let loc = match (&f.path, f.line_range) {
        (Some(p), Some((s, e))) => format!("{p}:{s}-{e}"),
        (Some(p), None) => p.clone(),
        _ => String::new(),
    };
    let name = f.name.clone().unwrap_or_else(|| f.id.clone());
    println!("- {name}  ({})  [{}]", f.kind, f.purity.as_str());
    if !loc.is_empty() {
        println!("    path: {loc}");
    }
    let c = &f.counts;
    println!(
        "    counts: branches {} · loops {} · returns {} · comparisons {} · nulls {} · throws {} · awaits {}",
        c.branches, c.loops, c.early_returns, c.comparisons, c.null_checks, c.throws, c.awaits,
    );
    if !f.impurity_signals.is_empty() {
        println!("    side effects: {}", f.impurity_signals.join(", "));
    }
    if !f.evidence.is_empty() {
        println!("    evidence lines:");
        for e in &f.evidence {
            println!("      L{} [{}] {}", e.line, e.tags.join(","), e.text);
        }
    }
    println!();
}

fn print_purity_human(report: &SymbolFactsReport) {
    println!("Graphity purity census (schema v{})", report.schema_version);
    println!(
        "analyzed {} · pure {} · side effects {} · unknown {}",
        report.stats.analyzed, report.stats.pure, report.stats.impure, report.stats.unknown,
    );
    println!();
    if report.facts.is_empty() {
        println!("(no symbols match the filters)");
        return;
    }
    for f in &report.facts {
        let loc = match (&f.path, f.line_range) {
            (Some(p), Some((s, _))) => format!("{p}:{s}"),
            (Some(p), None) => p.clone(),
            _ => String::new(),
        };
        let name = f.name.clone().unwrap_or_else(|| f.id.clone());
        let signals = if f.impurity_signals.is_empty() {
            String::new()
        } else {
            format!("  <{}>", f.impurity_signals.join(","))
        };
        println!("[{}] {name}  {loc}{signals}", f.purity.as_str());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_purity_accepts_known_values() {
        assert_eq!(parse_purity("pure").unwrap(), Purity::Pure);
        assert_eq!(parse_purity("IMPURE").unwrap(), Purity::Impure);
        assert_eq!(parse_purity("unknown").unwrap(), Purity::Unknown);
        assert!(parse_purity("nope").is_err());
    }
}
