//! `graphity suggest-tests` — test suggestions from facts (P24 gap #5).
//!
//! ```text
//! graphity suggest-tests                 # prioritised checklist, branchy first
//! graphity suggest-tests --only-pure     # cheap deterministic wins first
//! graphity suggest-tests --max 20        # top 20 highest-value symbols
//! graphity suggest-tests --json          # machine-readable for an agent
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::test_suggestions::{
    analyze_test_suggestions, TestSuggestionsOptions, TestSuggestionsReport,
};

#[derive(Debug, Clone)]
pub struct SuggestTestsRunArgs {
    pub repo_root: PathBuf,
    pub include_types: bool,
    pub only_pure: bool,
    pub min_priority: u32,
    pub max: usize,
    pub json: bool,
}

pub fn run(args: SuggestTestsRunArgs) -> Result<()> {
    let report = analyze_test_suggestions(TestSuggestionsOptions {
        repo_root: args.repo_root,
        include_types: args.include_types,
        only_pure: args.only_pure,
        min_priority: args.min_priority,
        max_symbols: args.max,
    })
    .context("generating test suggestions")?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serializing test suggestions")?
        );
    } else {
        print_human(&report);
    }
    Ok(())
}

fn print_human(report: &TestSuggestionsReport) {
    println!("Graphity test suggestions (schema v{})", report.schema_version);
    println!(
        "analyzed {} · with suggestions {} · total suggestions {} · printed {}{}",
        report.stats.analyzed,
        report.stats.with_suggestions,
        report.stats.total_suggestions,
        report.stats.returned,
        if report.stats.truncated {
            "(truncated)"
        } else {
            ""
        },
    );
    println!();
    if report.items.is_empty() {
        println!("(no symbols reach the priority threshold)");
        return;
    }
    for item in &report.items {
        let loc = match (&item.path, item.line_range) {
            (Some(p), Some((s, e))) => format!("{p}:{s}-{e}"),
            (Some(p), None) => p.clone(),
            _ => String::new(),
        };
        let name = item.name.clone().unwrap_or_else(|| item.id.clone());
        println!(
            "- {name}  ({})  [{}]  priority {}",
            item.kind, item.purity, item.priority
        );
        if !loc.is_empty() {
            println!("    path: {loc}");
        }
        for s in &item.suggestions {
            println!("    [{}] {}", s.kind.as_str(), s.message);
            for h in &s.hints {
                println!("        · {h}");
            }
        }
        println!();
    }
}
