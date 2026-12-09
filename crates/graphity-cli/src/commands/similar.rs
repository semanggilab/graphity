//! `graphity similar` — P18 tier 1 + tier 2 duplicate report.
//!
//! Tier 1 (`exact_ast`): function / method bodies that collapse to
//! identical normalized token streams after stripping identifiers,
//! literals and comments.
//!
//! Tier 2 (`near_token`, SimHash): pairs whose SimHash over k-shingles
//! has small Hamming distance — catches "copy + rename a few fields,
//! add or remove a couple of statements".
//!
//! Output is always a candidate list — never an auto-merge instruction.
//!
//! ```text
//! graphity similar
//! graphity similar --mode exact
//! graphity similar --mode near --min-score 0.8
//! graphity similar --node python::app/foo.py::bar
//! graphity similar --format json
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::similarity::{
    analyze_similarity, SimilarityCluster, SimilarityMode, SimilarityOptions, SimilarityReport,
};

use super::output::TextJsonFormat;

#[derive(Debug, Clone)]
pub struct SimilarRunArgs {
    pub repo_root: PathBuf,
    pub focus_symbol_id: Option<String>,
    pub min_tokens: usize,
    pub min_cluster_size: usize,
    pub mode: SimilarityMode,
    pub min_similarity: f32,
    pub shingle_k: usize,
    pub max_pairwise: usize,
    pub format: TextJsonFormat,
}

pub fn run(args: SimilarRunArgs) -> Result<()> {
    let report = analyze_similarity(SimilarityOptions {
        repo_root: args.repo_root,
        min_tokens: args.min_tokens,
        min_cluster_size: args.min_cluster_size,
        focus_symbol_id: args.focus_symbol_id,
        mode: args.mode,
        min_similarity: args.min_similarity,
        shingle_k: args.shingle_k,
        max_pairwise_symbols: args.max_pairwise,
    })
    .context("running similarity analysis")?;
    match args.format {
        TextJsonFormat::Json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).context("serialising similarity report")?
            );
        }
        TextJsonFormat::Text => print_text(&report),
    }
    Ok(())
}

fn print_text(report: &SimilarityReport) {
    println!("Graphity similar (tier 1 structural fingerprint + tier 2 SimHash near-duplicates)");
    println!(
        "functions scanned {} · skipped {} · clusters printed {} (exact {} · near {})",
        report.stats.symbols_scanned,
        report.stats.symbols_skipped,
        report.stats.clusters_reported,
        report.stats.exact_clusters,
        report.stats.near_clusters,
    );
    if report.stats.near_pairwise_skipped {
        println!(
            "⚠ near tier skipped (uncovered symbols exceed the --max-pairwise cap). Narrow the code roots or raise the cap explicitly and retry."
        );
    }
    println!();
    if report.clusters.is_empty() {
        println!("(no similar-code clusters meet the thresholds)");
        println!(
            "note: tier 3 business duplication (graph neighbourhood) ships in a later iteration; use `graphity search` and `graphity graph --focus <id>` to review single-symbol context first."
        );
        return;
    }
    for (i, cluster) in report.clusters.iter().enumerate() {
        print_cluster(i, cluster);
    }
    println!();
    println!(
        "note: this report is a candidate list only - inspect context with `graphity graph --focus <id>` or `graphity search` before merging / deleting anything."
    );
}

fn print_cluster(index: usize, cluster: &SimilarityCluster) {
    let score_suffix = match cluster.similarity_score {
        Some(s) => format!(" · similarity {:.2}", s),
        None => String::new(),
    };
    println!(
        "== cluster #{} · {} · {} members · {} tokens · fingerprint {}{} ==",
        index + 1,
        cluster.duplicate_type,
        cluster.members.len(),
        cluster.normalized_token_count,
        cluster.fingerprint,
        score_suffix,
    );
    println!("suggestion: {}", cluster.recommendation);
    for member in &cluster.members {
        let range = member
            .line_range
            .map(|(s, e)| format!(":{s}-{e}"))
            .unwrap_or_default();
        println!(
            "  - {label}  ({kind})\n      id:   {id}\n      path: {path}{range}",
            label = member.label,
            kind = member.kind,
            id = member.id,
            path = member.path,
        );
    }
    println!();
}

#[cfg(test)]
mod tests {
    use graphity_engine::similarity::{
        SimilarityCluster, SimilarityMember, SimilarityReport, SimilarityStats,
        SIMILARITY_SCHEMA_VERSION,
    };

    fn exact_cluster() -> SimilarityCluster {
        SimilarityCluster {
            fingerprint: "deadbeefcafebabe".into(),
            duplicate_type: "exact_ast".into(),
            members: vec![
                SimilarityMember {
                    id: "python::app/a.py::fa".into(),
                    kind: "python_function".into(),
                    label: "fa".into(),
                    path: "app/a.py".into(),
                    line_range: Some((1, 5)),
                },
                SimilarityMember {
                    id: "python::app/b.py::fb".into(),
                    kind: "python_function".into(),
                    label: "fb".into(),
                    path: "app/b.py".into(),
                    line_range: Some((1, 5)),
                },
            ],
            normalized_token_count: 24,
            recommendation: "review".into(),
            similarity_score: None,
        }
    }

    fn near_cluster() -> SimilarityCluster {
        SimilarityCluster {
            fingerprint: "1234567812345678".into(),
            duplicate_type: "near_token".into(),
            members: vec![
                SimilarityMember {
                    id: "python::app/c.py::fc".into(),
                    kind: "python_function".into(),
                    label: "fc".into(),
                    path: "app/c.py".into(),
                    line_range: Some((1, 8)),
                },
                SimilarityMember {
                    id: "python::app/d.py::fd".into(),
                    kind: "python_function".into(),
                    label: "fd".into(),
                    path: "app/d.py".into(),
                    line_range: Some((1, 9)),
                },
            ],
            normalized_token_count: 40,
            recommendation: "review".into(),
            similarity_score: Some(0.875),
        }
    }

    #[test]
    fn report_serialisation_distinguishes_exact_and_near_clusters() {
        let report = SimilarityReport {
            schema_version: SIMILARITY_SCHEMA_VERSION,
            stats: SimilarityStats {
                symbols_scanned: 8,
                symbols_skipped: 2,
                clusters_reported: 2,
                exact_clusters: 1,
                near_clusters: 1,
                near_pairwise_skipped: false,
            },
            clusters: vec![exact_cluster(), near_cluster()],
        };
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("\"duplicate_type\":\"exact_ast\""));
        assert!(json.contains("\"duplicate_type\":\"near_token\""));
        // Exact cluster omits similarity_score; near cluster carries it.
        assert!(!json.contains("\"similarity_score\":null"));
        assert!(json.contains("\"similarity_score\":0.875"));
        assert!(json.contains("\"exact_clusters\":1"));
        assert!(json.contains("\"near_clusters\":1"));
    }
}
