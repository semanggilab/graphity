//! `graphity dead-code` — reports symbols that no entry point can
//! reach, with explicit confidence + reasons. Never auto-deletes.
//!
//! ```text
//! graphity dead-code                       # default: medium+
//! graphity dead-code --json                # JSON for agents
//! graphity dead-code --min-confidence high # only confident hits
//! graphity dead-code --include-tests       # also report orphan tests
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::dead_code::{
    analyze_dead_code, DeadCodeCandidate, DeadCodeConfidence, DeadCodeOptions, DeadCodeReport,
};

#[derive(Debug, Clone)]
pub struct DeadCodeRunArgs {
    pub repo_root: PathBuf,
    pub min_confidence: DeadCodeConfidence,
    pub include_tests: bool,
    pub json: bool,
}

pub fn run(args: DeadCodeRunArgs) -> Result<()> {
    let report = analyze_dead_code(DeadCodeOptions {
        repo_root: args.repo_root,
        min_confidence: args.min_confidence,
        include_tests: args.include_tests,
    })
    .context("running dead-code analysis")?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serialising dead-code report")?
        );
    } else {
        print_human(&report);
    }
    Ok(())
}

fn print_human(report: &DeadCodeReport) {
    println!("Graphity dead-code");
    println!(
        "total symbols {} · entry points {} · reachable {} · possibly dead {} · filtered by ignore {}",
        report.stats.total_code_symbols,
        report.stats.entrypoints,
        report.stats.reachable,
        report.stats.possibly_dead,
        report.stats.ignored_by_pattern,
    );
    println!("minimum confidence: {}", report.min_confidence);
    println!();
    if report.candidates.is_empty() {
        println!("(no dead-code candidates match the filters)");
        return;
    }
    let mut last_bucket: Option<DeadCodeConfidence> = None;
    for c in &report.candidates {
        if last_bucket != Some(c.confidence) {
            println!();
            println!("== confidence: {} ==", confidence_label(c.confidence));
            last_bucket = Some(c.confidence);
        }
        print_candidate(c);
    }
    println!();
    println!(
        "note: this report never deletes files. Confirm with `graphity graph --focus <id>` or `graphity search` that the symbol is not used via reflection / code generation / external consumers before deleting."
    );
    let block = render_warnings_block(&report.warnings);
    if !block.is_empty() {
        print!("{block}");
    }
}

/// Build the human-readable warnings tail (`== Warnings ==`). Returns
/// an empty string when there is nothing to render so callers can
/// guard `print!` without printing a stray blank line.
fn render_warnings_block(warnings: &[String]) -> String {
    if warnings.is_empty() {
        return String::new();
    }
    let mut s = String::new();
    s.push('\n');
    s.push_str("== Warnings ==\n");
    for w in warnings {
        s.push_str(&format!("  - {w}\n"));
    }
    s
}

fn print_candidate(c: &DeadCodeCandidate) {
    let line = c
        .line_range
        .map(|(s, e)| format!(":{s}-{e}"))
        .unwrap_or_default();
    let path = c.path.clone().unwrap_or_default();
    println!("- {}  ({})", c.label, c.kind);
    println!("    id: {}", c.id);
    if !path.is_empty() {
        println!("    path: {path}{line}");
    }
    if !c.reasons.is_empty() {
        println!("    reasons:");
        for r in &c.reasons {
            println!("      - {r}");
        }
    }
    if !c.inbound_sources.is_empty() {
        println!("    inbound sources:");
        for src in c.inbound_sources.iter().take(5) {
            println!("      - {src}");
        }
        if c.inbound_sources.len() > 5 {
            println!("      ... {} more", c.inbound_sources.len() - 5);
        }
    }
}

fn confidence_label(c: DeadCodeConfidence) -> &'static str {
    match c {
        DeadCodeConfidence::High => "high — very likely safe to delete (manual review still advised)",
        DeadCodeConfidence::Medium => "medium — may be used by frameworks / reflection / external consumers",
        DeadCodeConfidence::Low => "low — forms only a dead island; weaker evidence",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // v0.3.0-A Phase 4 — CLI human renderer surfaces engine warnings.

    #[test]
    fn render_warnings_block_empty_returns_empty_string() {
        assert_eq!(render_warnings_block(&[]), "");
    }

    #[test]
    fn render_warnings_block_lists_each_warning_with_header_and_dash() {
        let block = render_warnings_block(&[
            "warn: inbound-quality lookup for node X failed: sqlite locked".to_string(),
            "warn: inbound-quality lookup for node Y failed: io error".to_string(),
        ]);
        assert!(
            block.contains("== Warnings =="),
            "expected `== Warnings ==` header, got: {block}",
        );
        assert!(
            block.contains("- warn: inbound-quality lookup for node X failed"),
            "expected first warning rendered with dash, got: {block}",
        );
        assert!(
            block.contains("- warn: inbound-quality lookup for node Y failed"),
            "expected second warning rendered with dash, got: {block}",
        );
        assert!(
            block.starts_with('\n'),
            "warnings block must start with a blank line so it's visually \
             separated from the candidates listing, got: {block:?}",
        );
    }
}
