//! P3 — `graphity logic` prints the business-logic confidence report.

use std::path::Path;

use anyhow::Result;
use graphity_engine::{
    run_logic_confidence, LogicConfidenceItem, LogicConfidenceKind, LogicConfidenceOptions,
    LogicConfidenceReport, LogicConfidenceSource,
};

pub fn run(repo_root: &Path, json: bool, only_risks: bool) -> Result<i32> {
    let mut report = run_logic_confidence(LogicConfidenceOptions {
        repo_root: repo_root.to_path_buf(),
    })?;
    if only_risks {
        report.items.retain(|it| it.verdict.is_risk());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_human(&report);
    }
    let exit = if report.items.iter().any(|it| {
        matches!(
            it.verdict,
            LogicConfidenceKind::StaleLink
                | LogicConfidenceKind::MissingLink
                | LogicConfidenceKind::MissingTest
        )
    }) {
        // CLI-friendly: exit 1 when hard risks (stale/missing) exist so CI can catch them.
        1
    } else {
        0
    };
    Ok(exit)
}

fn print_human(report: &LogicConfidenceReport) {
    if !report.warnings.is_empty() {
        for w in &report.warnings {
            tracing::warn!("{w}");
        }
    }
    let s = &report.summary;
    println!("Graphity logic confidence report");
    println!("repo: {}", report.repo_root);
    println!(
        "summary: confirmed {} / needs review {} / needs changes {} / missing tests {} / missing docs {} / unlinked {} / candidates {} / rejected {} / unknown {}",
        s.confirmed_link,
        s.stale_link,
        s.needs_changes,
        s.missing_test,
        s.missing_doc,
        s.missing_link,
        s.candidate_only,
        s.rejected,
        s.unknown,
    );
    if report.items.is_empty() {
        println!();
        println!("(no requirement / business-candidate entries)");
        return;
    }
    println!();
    for (i, it) in report.items.iter().enumerate() {
        print_item(i + 1, it);
    }
}

fn print_item(index: usize, it: &LogicConfidenceItem) {
    let kind_label = match it.kind {
        LogicConfidenceSource::Requirement => "requirement",
        LogicConfidenceSource::BusinessCandidate => "AI candidate",
    };
    let conf = it
        .confidence
        .map(|v| format!("{:.2}", v))
        .unwrap_or_else(|| "—".into());
    println!(
        "[{:>2}] {} [{}] {}",
        index, it.label_cn, kind_label, it.title
    );
    println!("     id: {}  confidence: {}", it.id, conf);
    if let Some(p) = it.path.as_deref() {
        println!("     file: {p}");
    }
    if !it.risks.is_empty() {
        println!("     risks:");
        for r in &it.risks {
            println!("       · {r}");
        }
    }
    if !it.issues.is_empty() {
        println!("     issues:");
        for issue in &it.issues {
            println!("       · {issue}");
        }
    }
    println!();
}
