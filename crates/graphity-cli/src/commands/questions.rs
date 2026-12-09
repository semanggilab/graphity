//! `graphity questions` — P19 clarifying-questions report.

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::questions::{analyze_questions, QuestionsOptions, QuestionsReport};

use super::output::TextJsonFormat;

#[derive(Debug, Clone)]
pub struct QuestionsRunArgs {
    pub repo_root: PathBuf,
    pub max_per_category: usize,
    pub format: TextJsonFormat,
}

pub fn run(args: QuestionsRunArgs) -> Result<()> {
    let report = analyze_questions(QuestionsOptions {
        repo_root: args.repo_root,
        max_per_category: args.max_per_category,
    })
    .context("computing clarification questions")?;
    match args.format {
        TextJsonFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&report).context("serialising questions report")?
        ),
        TextJsonFormat::Text => print_text(&report),
    }
    Ok(())
}

fn print_text(r: &QuestionsReport) {
    println!("Graphity questions (P19 · AI clarification pack)");
    println!("total: {} questions", r.stats.total_questions);
    for (cat, n) in &r.stats.by_category {
        println!("  · {cat}: {n}");
    }
    println!();
    if r.questions.is_empty() {
        println!("(the code graph is already complete enough - no facts need clarification)");
        return;
    }
    let mut last_category: Option<&str> = None;
    for q in &r.questions {
        if Some(q.category.as_str()) != last_category {
            println!();
            println!("== {} ({}) ==", q.category, q.severity);
            last_category = Some(q.category.as_str());
        }
        println!("  Q: {}", q.prompt);
        if let Some(id) = q.artifact_id.as_deref() {
            println!("     id:   {}", id);
        }
        if let Some(p) = q.path.as_deref() {
            println!("     path: {}", p);
        }
    }
    println!();
    println!(
        "note: this list is for an AI assistant or reviewer - it does not decide accept / reject automatically. Every question carries an artifact id; use `graphity graph --focus <id>` to inspect the context."
    );
}
