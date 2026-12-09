use std::path::Path;

use anyhow::{Context, Result};
use graphity_engine::effects::{EffectsCard, WritersResult};
use graphity_engine::trace::TraceOptions;

pub fn run_effects(root: &Path, query: &str, json: bool) -> Result<()> {
    let card = graphity_engine::effects::run_effects(TraceOptions::new(root, query))
        .context("analyzing business effects")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&card)?);
    } else {
        print_card(&card);
    }
    Ok(())
}

fn print_card(card: &EffectsCard) {
    println!("business action: {}", card.entry);
    println!("entry: {}", if card.seeds.is_empty() { "no hits".into() } else { card.seeds.join(", ") });
    println!("table operations ({} evidence):", card.tables.len());
    for row in card.tables.iter().take(40) {
        let columns = if row.columns.is_empty() { String::new() } else { format!(" [{}]", row.columns.join(", ")) };
        println!("  {} {}{} · {} {:.0}% · {}", row.operation, row.table, columns, row.certainty, row.confidence * 100.0, row.source.as_deref().unwrap_or("unknown source"));
    }
    if card.tables.len() > 40 { println!("  …{} more table-evidence rows; use --json to see them", card.tables.len() - 40); }
    println!("external calls ({}):", card.external_calls.len());
    for item in card.external_calls.iter().take(20) { println!("  {} {} · {}", item.effect, item.name, item.source.as_deref().unwrap_or("unknown source")); }
    if card.external_calls.len() > 20 { println!("  …{} more; use --json to see them", card.external_calls.len() - 20); }
    println!("events ({}):", card.events.len());
    for item in card.events.iter().take(20) { println!("  {} · {}", item.name, item.source.as_deref().unwrap_or("unknown source")); }
    if card.events.len() > 20 { println!("  …{} more; use --json to see them", card.events.len() - 20); }
    println!("transaction groups ({}):", card.transactions.groups.len());
    for group in &card.transactions.groups {
        println!("  {} · {} · {} nodes{}", group.owner, group.propagation, group.nodes.len(), group.no_rollback_for.as_ref().map(|v| format!(" · noRollbackFor={v}")).unwrap_or_default());
    }
    println!("risks ({}):", card.transactions.risks.len());
    for risk in &card.transactions.risks { println!("  {} · {}", risk.kind, risk.at); }
    println!("unresolved calls: {}", card.unresolved_count);
    for gap in &card.breakpoints { println!("  {}:{} {} · {}", gap.path, gap.line, gap.reason, gap.expression.replace('\n', " ")); }
    if card.breakpoints_truncated { println!("  …more breakpoints; use --json to see them or narrow the entry points"); }
    println!("confirmed effect-chain ratio: {:.1}%", card.confirmed_effect_ratio * 100.0);
    if card.truncated { println!("chain truncated: widen the trace depth or node cap and re-run"); }
}

pub fn run_writers(root: &Path, table: &str, json: bool) -> Result<()> {
    let result = graphity_engine::effects::run_writers(root, table).context("finding table writers")?;
    if json { println!("{}", serde_json::to_string_pretty(&result)?); } else { print_writers(&result); }
    Ok(())
}

fn print_writers(result: &WritersResult) {
    println!("table: {} · write evidence {} · entry points {}", result.table, result.write_edges, result.entries.len());
    for entry in result.entries.iter().take(100) {
        println!("  {} {} · {} · {}", entry.kind, entry.id, entry.certainty, entry.path.as_deref().unwrap_or("unknown source"));
    }
    if result.entries.len() > 100 { println!("  …{} more entry points; use --json to see them", result.entries.len() - 100); }
    if result.truncated { println!("reverse chain truncated: results are incomplete"); }
}
