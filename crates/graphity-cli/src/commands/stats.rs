//! `graphity stats` — summarise the per-command usage ledger written to
//! `<repo_root>/.groundgraph/stats.jsonl`.
//!
//! Every CLI invocation appends one record (command, duration, ok, metrics).
//! This command aggregates them into per-command call counts, total/avg/max
//! duration, error counts, and summed metrics (nodes queried / results returned
//! / coverage …) — answering "how often each command ran and what it returned".

use std::path::PathBuf;

use anyhow::Result;
use graphity_engine::config::workspace_dir_for_repo;
use graphity_engine::stats::{summarize_files, StatsSummary, STATS_REL_PATH};

pub struct StatsRunArgs {
    pub repo_root: PathBuf,
    pub json: bool,
    pub reset: bool,
}

pub fn run(args: StatsRunArgs) -> Result<()> {
    let workspace_dir = workspace_dir_for_repo(&args.repo_root)?;
    let path = workspace_dir.join(STATS_REL_PATH);
    // The ledger rotates at a size cap (#250): old records spill into a single
    // `.1` sibling, so the summary must fold both files and reset must clear both.
    let rotated = workspace_dir.join(format!("{STATS_REL_PATH}.1"));

    if args.reset {
        let existed = path.exists() || rotated.exists();
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        if rotated.exists() {
            std::fs::remove_file(&rotated)?;
        }
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "reset": true,
                    "existed": existed,
                    "path": path.display().to_string(),
                }))?
            );
        } else if existed {
            println!("command statistics cleared: {}", path.display());
        } else {
            println!("no statistics ledger exists; nothing to clear: {}", path.display());
        }
        return Ok(());
    }

    let summary = summarize_files(&[rotated.as_path(), path.as_path()])?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }

    print_human(&summary, &path.display().to_string());
    Ok(())
}

fn print_human(summary: &StatsSummary, path: &str) {
    println!("Graphity command statistics");
    println!("ledger: {path}");
    if summary.total_calls == 0 {
        println!("(no records yet: they accumulate automatically as you run commands)");
        return;
    }
    println!(
        "total: {} calls, {} failures",
        summary.total_calls, summary.total_errors
    );
    println!();
    println!(
        "{:<18} {:>6} {:>6} {:>9} {:>8} {:>8}  metrics (accumulated)",
        "command", "calls", "fails", "total ms", "avg ms", "max ms"
    );
    println!("{}", "-".repeat(78));
    for c in &summary.commands {
        let metrics = if c.metrics.is_empty() {
            String::new()
        } else {
            c.metrics
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!(
            "{:<18} {:>6} {:>6} {:>9} {:>8.1} {:>8}  {}",
            c.command, c.calls, c.errors, c.total_ms, c.avg_ms, c.max_ms, metrics
        );
    }
}
