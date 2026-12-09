//! P5: CLI candidate review loop.
//!
//! Three entry points:
//! - `graphity candidate list`     list pending / reviewed candidates (numbered)
//! - `graphity candidate show <id>` show one candidate's full business description, evidence, risks, open questions
//! - `graphity candidate review <id> --accept|--reject|--needs-changes|--pending [--note "..."] [--answer "Q…"]`
//!   and write review verdicts back to `.groundgraph/candidates/business_logic.yaml`.

use std::path::Path;

use anyhow::{Context, Result};
use graphity_engine::graph::GraphLayer;
use graphity_engine::{
    apply_review, list_for_review, BusinessCandidate, CandidateListSnapshot, ReviewStatus,
    ReviewVerdict,
};

use crate::commands::graph_mermaid::{render_parts, MermaidEdge, MermaidNode};

/// P14 — output format for `graphity candidate show`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateShowFormat {
    Text,
    Json,
    Mermaid,
}

/// CLI status filter options.
#[derive(Debug, Clone, Copy)]
pub enum ListMode {
    /// Only list candidates that still need review (default).
    Pending,
    /// List all candidates, including accepted / rejected ones.
    All,
}

pub fn run_list(repo_root: &Path, mode: ListMode, json: bool) -> Result<()> {
    let snapshot = list_for_review(repo_root)
        .with_context(|| format!("loading candidates ({})", repo_root.display()))?;
    if json {
        print_json(&snapshot, mode)?;
    } else {
        print_human_list(&snapshot, mode);
    }
    Ok(())
}

pub fn run_show(repo_root: &Path, candidate_id: &str, format: CandidateShowFormat) -> Result<i32> {
    let snapshot = list_for_review(repo_root)
        .with_context(|| format!("loading candidates ({})", repo_root.display()))?;
    let candidate = snapshot
        .needs_review
        .iter()
        .chain(snapshot.already_reviewed.iter())
        .find(|c| c.id == candidate_id);
    let Some(c) = candidate else {
        eprintln!("graphity: candidate `{candidate_id}` not found.");
        return Ok(2);
    };
    match format {
        CandidateShowFormat::Json => println!("{}", serde_json::to_string_pretty(c)?),
        CandidateShowFormat::Text => print_human_show(c),
        CandidateShowFormat::Mermaid => print!("{}", render_candidate_mermaid(c)),
    }
    Ok(0)
}

/// Render a candidate as a local Mermaid `flowchart LR`:
///
/// * the candidate itself is a Confirmed (accepted) or Candidate
///   (other) shape — matching the conventions of `graph_mermaid.rs`;
/// * each cited evidence id becomes a Fact rectangle annotated with
///   the artifact kind it encodes (`dart_method`, `test_case`,
///   `doc_section`, …) so reviewers can read it without looking up
///   the artifact id grammar;
/// * the edge from candidate → evidence is labelled `evidence` and
///   uses the Candidate dashed arrow when the candidate is unconfirmed
///   so the diagram doesn't visually promote evidence into "fact".
pub fn render_candidate_mermaid(c: &BusinessCandidate) -> String {
    let candidate_layer = match c.review_status() {
        Some(ReviewStatus::Accepted) => GraphLayer::Confirmed,
        _ => GraphLayer::Candidate,
    };
    let candidate_node_id = format!("candidate::{}", c.id);
    let candidate_label = if c.description.trim().is_empty() {
        c.name.clone()
    } else {
        let first_line = c
            .description
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("");
        if first_line.is_empty() || first_line == c.name {
            c.name.clone()
        } else {
            format!("{} — {}", c.name, truncate_for_terminal(first_line, 60))
        }
    };

    let mut nodes = vec![MermaidNode {
        id: candidate_node_id.clone(),
        label: candidate_label,
        layer: candidate_layer,
        path: None,
    }];
    let mut edges: Vec<MermaidEdge> = Vec::new();

    for ev in &c.evidence {
        let (kind, body) = ev
            .split_once("::")
            .map(|(k, b)| (k.to_string(), b.to_string()))
            .unwrap_or_else(|| ("evidence".into(), ev.clone()));
        let (file_part, symbol_part) = body
            .split_once('#')
            .map(|(f, s)| (Some(f.to_string()), Some(s.to_string())))
            .unwrap_or((Some(body.clone()), None));
        let label = match (&symbol_part, &kind) {
            (Some(sym), _) => format!("{sym} [{kind}]"),
            (None, kind) => format!("{} [{kind}]", file_part.clone().unwrap_or_default()),
        };
        nodes.push(MermaidNode {
            id: ev.clone(),
            label,
            layer: GraphLayer::Fact,
            path: file_part,
        });
        edges.push(MermaidEdge {
            from: candidate_node_id.clone(),
            to: ev.clone(),
            kind: "evidence".into(),
            layer: candidate_layer,
        });
    }

    let status = match c.review_status() {
        Some(ReviewStatus::Accepted) => "accepted",
        Some(ReviewStatus::Rejected) => "rejected",
        Some(ReviewStatus::NeedsChanges) => "needs_changes",
        Some(ReviewStatus::Pending) => "pending",
        None => "ai_proposed",
    };
    let notes = vec![format!(
        "graphity candidate show {} status={} evidence={} confidence={}",
        c.id,
        status,
        c.evidence.len(),
        c.confidence
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "—".into())
    )];
    render_parts(&nodes, &edges, &notes)
}

pub struct ReviewArgs<'a> {
    pub status: ReviewStatus,
    pub reviewer: Option<&'a str>,
    pub note: Option<&'a str>,
    /// Answered / ignored open-question text.
    pub answered: Vec<String>,
    pub json: bool,
}

pub fn run_review(repo_root: &Path, candidate_id: &str, args: ReviewArgs<'_>) -> Result<i32> {
    let verdict = ReviewVerdict {
        status: args.status,
        reviewer: args.reviewer.map(String::from),
        note: args.note.map(String::from),
        answered_questions: args.answered,
        reviewed_at: None,
    };
    let outcome = apply_review(repo_root, candidate_id, verdict)
        .with_context(|| format!("writing back review verdict ({})", candidate_id))?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!(
            "review recorded: candidate `{}` state = {} (written to {})",
            outcome.candidate_id,
            outcome.status,
            outcome.path.display()
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Human-readable text output
// ---------------------------------------------------------------------------

fn print_human_list(snapshot: &CandidateListSnapshot, mode: ListMode) {
    if snapshot.warnings.iter().any(|w| !w.is_empty()) {
        for w in &snapshot.warnings {
            tracing::warn!("{w}");
        }
    }
    println!("Graphity candidate review list");
    println!("file: {}", snapshot.path.display());
    println!(
        "pending: {}, reviewed: {}.",
        snapshot.needs_review.len(),
        snapshot.already_reviewed.len()
    );

    if matches!(mode, ListMode::All | ListMode::Pending) {
        println!();
        println!("== pending ({}) ==", snapshot.needs_review.len());
        if snapshot.needs_review.is_empty() {
            println!("(none)");
        } else {
            for (i, c) in snapshot.needs_review.iter().enumerate() {
                print_list_entry(i + 1, c);
            }
        }
    }

    if matches!(mode, ListMode::All) {
        println!();
        println!("== reviewed ({}) ==", snapshot.already_reviewed.len());
        if snapshot.already_reviewed.is_empty() {
            println!("(none)");
        } else {
            for (i, c) in snapshot.already_reviewed.iter().enumerate() {
                print_list_entry(i + 1, c);
            }
        }
    }

    println!();
    println!(
        "note: `graphity candidate show <id>` for details;\
         `graphity candidate review <id> --accept|--reject|--needs-changes|--pending --note \"...\"` writes the verdict back."
    );
}

fn print_list_entry(index: usize, c: &BusinessCandidate) {
    let conf = c
        .confidence
        .map(|v| format!("{:.2}", v))
        .unwrap_or_else(|| "—".into());
    let status_label = status_label_cn(c);
    println!();
    println!("[{:>2}] {}  ({})", index, c.name, c.id);
    println!("     state: {}  confidence: {}", status_label, conf);
    if !c.description.trim().is_empty() {
        for line in c.description.lines().take(4) {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            println!("     {}", truncate_for_terminal(line, 100));
        }
    }
    if !c.risks.is_empty() {
        println!("     risks:");
        for r in &c.risks {
            println!("       · {}", truncate_for_terminal(r, 96));
        }
    }
    if let Some(rec) = c.recommendation.as_deref() {
        println!("     suggestion: {}", truncate_for_terminal(rec, 96));
    }
    let pending = c.pending_open_questions();
    if !pending.is_empty() {
        println!("     open questions ({}):", pending.len());
        for q in pending {
            println!("       ? {}", truncate_for_terminal(q, 96));
        }
    }
    if let Some(review) = c.review.as_ref() {
        let mut bits = Vec::new();
        if let Some(r) = review.reviewer.as_deref() {
            bits.push(format!("by {r}"));
        }
        if let Some(t) = review.reviewed_at.as_deref() {
            bits.push(format!("at {t}"));
        }
        if !bits.is_empty() {
            println!("     review: {}", bits.join(", "));
        }
        if let Some(n) = review.note.as_deref() {
            println!("     note: {}", truncate_for_terminal(n, 100));
        }
    }
}

fn print_human_show(c: &BusinessCandidate) {
    println!("candidate: {}", c.name);
    println!("ID: {}", c.id);
    println!(
        "state: {}  confidence: {}",
        status_label_cn(c),
        c.confidence
            .map(|v| format!("{:.2}", v))
            .unwrap_or_else(|| "—".into())
    );
    if !c.description.trim().is_empty() {
        println!();
        println!("business description:");
        for line in c.description.lines() {
            println!("  {line}");
        }
    }
    if !c.evidence.is_empty() {
        println!();
        println!("evidence ({}):", c.evidence.len());
        for e in &c.evidence {
            println!("  · {e}");
        }
    }
    if !c.risks.is_empty() {
        println!();
        println!("risks ({}):", c.risks.len());
        for r in &c.risks {
            println!("  · {r}");
        }
    }
    if let Some(rec) = c.recommendation.as_deref() {
        println!();
        println!("suggestion: {rec}");
    }
    let pending = c.pending_open_questions();
    if !pending.is_empty() {
        println!();
        println!("open questions ({}):", pending.len());
        for (i, q) in pending.iter().enumerate() {
            println!("  {}. {}", i + 1, q);
        }
    }
    if let Some(review) = c.review.as_ref() {
        println!();
        println!("latest review:");
        println!("  state: {}", review.status);
        if let Some(r) = review.reviewer.as_deref() {
            println!("  reviewer: {r}");
        }
        if let Some(t) = review.reviewed_at.as_deref() {
            println!("  time: {t}");
        }
        if let Some(n) = review.note.as_deref() {
            println!("  note: {n}");
        }
        if !review.answered_questions.is_empty() {
            println!("  answered:");
            for q in &review.answered_questions {
                println!("    · {q}");
            }
        }
    }
    println!();
    println!(
        "action: `graphity candidate review {} --accept|--reject|--needs-changes|--pending --note \"...\"`",
        c.id
    );
}

fn status_label_cn(c: &BusinessCandidate) -> String {
    match c.review_status() {
        Some(ReviewStatus::Accepted) => "accepted".into(),
        Some(ReviewStatus::Rejected) => "rejected".into(),
        Some(ReviewStatus::NeedsChanges) => "needs changes".into(),
        Some(ReviewStatus::Pending) => "pending".into(),
        None => "AI candidate (unreviewed)".into(),
    }
}

fn truncate_for_terminal(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn print_json(snapshot: &CandidateListSnapshot, mode: ListMode) -> Result<()> {
    use serde::Serialize;
    #[derive(Serialize)]
    struct CandidateSummary<'a> {
        id: &'a str,
        name: &'a str,
        status_cn: String,
        confidence: Option<f32>,
        description: &'a str,
        risks: &'a [String],
        recommendation: Option<&'a str>,
        evidence: &'a [String],
        pending_open_questions: Vec<&'a str>,
        review: Option<&'a graphity_engine::CandidateReview>,
    }
    #[derive(Serialize)]
    struct Out<'a> {
        path: &'a std::path::Path,
        warnings: &'a [String],
        needs_review: Vec<CandidateSummary<'a>>,
        already_reviewed: Vec<CandidateSummary<'a>>,
    }

    fn summarise(c: &BusinessCandidate) -> CandidateSummary<'_> {
        CandidateSummary {
            id: &c.id,
            name: &c.name,
            status_cn: match c.review_status() {
                Some(ReviewStatus::Accepted) => "accepted".into(),
                Some(ReviewStatus::Rejected) => "rejected".into(),
                Some(ReviewStatus::NeedsChanges) => "needs changes".into(),
                Some(ReviewStatus::Pending) => "pending".into(),
                None => "ai_proposed".into(),
            },
            confidence: c.confidence.map(|v| v.get()),
            description: &c.description,
            risks: &c.risks,
            recommendation: c.recommendation.as_deref(),
            evidence: &c.evidence,
            pending_open_questions: c.pending_open_questions(),
            review: c.review.as_ref(),
        }
    }

    let needs: Vec<_> = snapshot.needs_review.iter().map(summarise).collect();
    let done: Vec<_> = if matches!(mode, ListMode::All) {
        snapshot.already_reviewed.iter().map(summarise).collect()
    } else {
        Vec::new()
    };
    let out = Out {
        path: &snapshot.path,
        warnings: &snapshot.warnings,
        needs_review: needs,
        already_reviewed: done,
    };
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

#[cfg(test)]
mod mermaid_tests {
    use super::*;
    use graphity_engine::{BusinessCandidate, CandidateReview};

    fn candidate_with(
        id: &str,
        name: &str,
        review: Option<CandidateReview>,
        evidence: &[&str],
    ) -> BusinessCandidate {
        let mut c = BusinessCandidate {
            id: id.into(),
            name: name.into(),
            description: format!("short description of {name}"),
            evidence: evidence.iter().map(|s| s.to_string()).collect(),
            confidence: Some(graphity_core::Confidence::new(0.82)),
            status: "proposed".into(),
            review,
            ..BusinessCandidate::default()
        };
        // status normalisation happens on YAML load; for the in-memory
        // accepted case the test sets `review.status = "accepted"`, so
        // leave `c.status` untouched here.
        c.recommendation = None;
        c
    }

    #[test]
    fn candidate_mermaid_renders_evidence_as_fact_rectangles_with_accepted_shape() {
        let review = CandidateReview {
            status: "accepted".into(),
            reviewer: None,
            note: None,
            reviewed_at: None,
            answered_questions: vec![],
        };
        let c = candidate_with(
            "complete_purchase_unlocks_pro",
            "Complete purchase unlocks Pro",
            Some(review),
            &[
                "dart_method::lib/purchase.dart#Purchase.complete",
                "test_case::test/purchase_test.dart#unlocks pro",
            ],
        );

        let out = render_candidate_mermaid(&c);
        assert!(out.starts_with("flowchart LR\n"));
        // Accepted candidate → Confirmed → rounded `(…)`.
        assert!(
            out.contains("n0(\""),
            "expected Confirmed rounded shape for accepted candidate, got: {out}"
        );
        // Evidence symbol → Fact rectangle, kind annotation present.
        assert!(
            out.contains("[dart_method]"),
            "missing dart_method tag: {out}"
        );
        assert!(out.contains("[test_case]"), "missing test_case tag: {out}");
        // Arrow uses Confirmed `-->` because the candidate is accepted.
        assert!(
            out.contains("-->|evidence|"),
            "expected `-->|evidence|` arrow: {out}"
        );
        // Summary comment carries status.
        assert!(
            out.contains("status=accepted"),
            "missing status note: {out}"
        );
        // No raw artifact ids leak into rendered output.
        assert!(!out.contains("dart_method::lib"));
    }

    #[test]
    fn candidate_mermaid_uses_candidate_shape_when_not_accepted() {
        let c = candidate_with(
            "unconfirmed",
            "An unconfirmed business candidate",
            None,
            &["doc_section::docs/x.md#Intro"],
        );
        let out = render_candidate_mermaid(&c);
        // Candidate parallelogram `[/.../]`.
        assert!(
            out.contains("n0[/\""),
            "expected Candidate parallelogram, got: {out}"
        );
        // Dashed arrow for unconfirmed.
        assert!(
            out.contains("-.->|evidence|"),
            "expected dashed arrow: {out}"
        );
        assert!(out.contains("status=ai_proposed"));
    }
}
