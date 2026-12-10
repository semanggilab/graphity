//! `graphity schema-index` — index DB schema (P25).
//!
//! Scans the repo for `CREATE TABLE` (`.sql`) and ORM entity annotations
//! (`@TableName` / `@Table` in `.java`) and writes each table (with columns)
//! into the graph as a `DbTable` node, so `graph-equiv` can audit data-contract
//! parity between a service and its rewrite. Also indexes MyBatis mapper XML
//! statements (`<select|insert|update|delete>`) as `SqlMapperStmt` nodes so the
//! query SQL becomes searchable graph evidence for porting.

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::schema_indexer::{index_schema, SchemaIndexStats};

#[derive(Debug, Clone)]
pub struct SchemaIndexRunArgs {
    pub repo_root: PathBuf,
    pub json: bool,
}

pub fn run(args: SchemaIndexRunArgs) -> Result<()> {
    let stats: SchemaIndexStats =
        index_schema(&args.repo_root).context("indexing database table structure (schema-index)")?;
    graphity_engine::stats::set_metric("tables", (stats.sql_tables + stats.orm_tables) as i64);
    graphity_engine::stats::set_metric("implicit_orm_tables", stats.implicit_orm_tables as i64);
    graphity_engine::stats::set_metric("external_tables", stats.external_tables as i64);
    graphity_engine::stats::set_metric("columns", stats.columns as i64);
    graphity_engine::stats::set_metric("mapper_stmts", stats.mapper_stmts as i64);
    graphity_engine::stats::set_metric(
        "data_layer_edges",
        (stats.stmt_method_edges + stats.stmt_table_edges) as i64,
    );
    graphity_engine::stats::set_metric("iface_impl_edges", stats.iface_impl_edges as i64);
    graphity_engine::stats::set_metric(
        "inline_sql_table_edges",
        stats.inline_sql_table_edges as i64,
    );
    graphity_engine::stats::set_metric("http_routes", stats.http_routes as i64);
    graphity_engine::stats::set_metric("route_method_edges", stats.route_method_edges as i64);
    graphity_engine::stats::set_metric("consumed_routes", stats.consumed_routes as i64);
    graphity_engine::stats::set_metric("route_consumer_edges", stats.route_consumer_edges as i64);
    if args.json {
        println!("{}", serde_json::to_string_pretty(&stats)?);
    } else {
        println!("Graphity schema index complete (DbTable / SqlMapperStmt nodes)");
        if stats.skipped_symlink_loops > 0 {
            println!(
                "symlink loops skipped: {} (linked directories pointing back into the walk)",
                stats.skipped_symlink_loops
            );
        }
        println!(
            "files scanned {} · SQL tables {} · ORM tables {} (incl. {} inferred from class-name conventions) · external tables (schema-less) {} · columns total {} · mapper statements {}",
            stats.files_scanned,
            stats.sql_tables,
            stats.orm_tables,
            stats.implicit_orm_tables,
            stats.external_tables,
            stats.columns,
            stats.mapper_stmts,
        );
        println!(
            "data-layer chain: method->SQL {} · SQL->table {} · interface->impl {} · inline SQL->table {} (endpoints reach tables directly)",
            stats.stmt_method_edges,
            stats.stmt_table_edges,
            stats.iface_impl_edges,
            stats.inline_sql_table_edges,
        );
        println!(
            "HTTP routes: {} · route->method {} (Spring handlers resolved by URL path)",
            stats.http_routes, stats.route_method_edges,
        );
        println!(
            "client-consumed routes: {} · caller->route {} (Dart callers resolved by URL path, aligned with the server side)",
            stats.consumed_routes, stats.route_consumer_edges,
        );
    }
    Ok(())
}
