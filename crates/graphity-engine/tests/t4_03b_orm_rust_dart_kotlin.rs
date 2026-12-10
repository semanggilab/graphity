//! T4.03.B / V33 — independent verification for stage-3 declarative ORM
//! indexing (R29): Rust (SeaORM/Diesel), Dart (drift/floor) and Kotlin
//! (Exposed/JPA-Room) models must land as `DbTable` nodes; lookalikes without
//! the framework's declaration markers must stay out; embedded `CREATE TABLE`
//! DDL keeps its existing coverage.
use graphity_core::NodeKind;
use graphity_engine::index::{index_repository, IndexOptions};
use graphity_store::Store;
use serde_json::Value;
use std::path::Path;

fn write(root: &Path, path: &str, source: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, source).unwrap();
}

fn columns_of(store: &Store, table: &str) -> Vec<String> {
    store
        .list_nodes_by_kind(NodeKind::DbTable)
        .unwrap()
        .into_iter()
        .find(|t| t.name.as_deref() == Some(table))
        .and_then(|t| t.metadata_json)
        .and_then(|m| serde_json::from_str::<Value>(&m).ok())
        .map(|m| {
            m["columns"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|c| c["name"].as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default()
        })
        .unwrap_or_else(|| panic!("table {table} missing"))
}

#[test]
fn t4_03b_rust_dart_kotlin_orm_models_become_db_tables() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, ".graphity.yaml", "repo:\n  root: .\n  default_branch: main\nstorage:\n  path: .graphity/graph.db\nlanguages: []\n");

    // Positive: SeaORM entity (explicit table + mapped column).
    write(
        root,
        "src/entity/task.rs",
        r#"
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "task_rows")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[sea_orm(column_name = "task_name")]
    pub name: String,
}
"#,
    );
    // Positive: Diesel `table!` DDL.
    write(
        root,
        "src/schema.rs",
        r#"
diesel::table! {
    user_accounts (id) {
        id -> Int4,
        email -> Varchar,
    }
}

// Adverse: a plain struct — no sea_orm / table! markers.
pub struct Config {
    pub name: String,
}
"#,
    );
    // Regression: embedded `CREATE TABLE` DDL in a Rust migration module.
    write(
        root,
        "src/migrations.rs",
        r#"
pub const UP: &str = "
CREATE TABLE app_meta (
  key TEXT PRIMARY KEY,
  value TEXT
);
";
"#,
    );

    // Positive: drift table (implicit snake-plural name, getter columns).
    write(
        root,
        "lib/db/tables.dart",
        r#"
class PostTags extends Table {
  TextColumn get tag => text()();
  IntColumn get id => integer().autoIncrement()();
}

// Adverse: not a drift Table subclass.
class Config {
  String get name => 'x';
}
"#,
    );
    // Positive: floor entity with explicit tableName + ColumnInfo.
    write(
        root,
        "lib/db/task_row.dart",
        r#"
import 'package:floor/floor.dart';

@Entity(tableName: 'task_rows')
class TaskRow {
  @PrimaryKey(autoIncrement: true)
  final int id;

  @ColumnInfo(name: 'task_name')
  final String name;
}
"#,
    );

    // Positive: Exposed table object (implicit snake name, explicit columns).
    write(
        root,
        "src/main/kotlin/db/Tables.kt",
        r#"
object UserAccounts : Table() {
    val id = integer("id")
    val email = varchar("email", 255)
}

// Adverse: a plain object — not an Exposed table.
object Config
"#,
    );
    // Positive: Room entity (explicit tableName + ColumnInfo).
    write(
        root,
        "src/main/kotlin/db/TaskRow.kt",
        r#"
@Entity(tableName = "task_rows")
data class TaskRow(
    @PrimaryKey(autoGenerate = true) val id: Int = 0,
    @ColumnInfo(name = "task_name") val name: String,
)
"#,
    );

    let _result = index_repository(IndexOptions::all(root)).unwrap();
    let store = Store::open(root.join(".graphity/graph.db")).unwrap();
    let tables = store.list_nodes_by_kind(NodeKind::DbTable).unwrap();
    let names: Vec<String> = tables
        .iter()
        .map(|t| t.name.clone().unwrap_or_default())
        .collect();

    // task_rows: SeaORM explicit + floor/Room explicit (same logical name,
    // distinct source paths); user_accounts: Diesel table!; post_tags: drift
    // implicit snake-plural; app_meta: embedded DDL regression.
    for expected in ["task_rows", "user_accounts", "post_tags", "app_meta"] {
        assert!(
            names.iter().any(|n| n == expected),
            "table {expected} missing in {names:?}"
        );
    }

    // Adverse lookalikes must not produce tables.
    assert!(
        !names.iter().any(|n| n.eq_ignore_ascii_case("config")),
        "adverse lookalike 'config' must not become a table: {names:?}"
    );

    // Column details.
    let sea_cols = columns_of(&store, "task_rows");
    assert!(
        sea_cols.contains(&"task_name".to_string()),
        "SeaORM/floor/Room column_name mapping missing: {sea_cols:?}"
    );
    let diesel_cols = columns_of(&store, "user_accounts");
    assert_eq!(
        diesel_cols,
        vec!["id".to_string(), "email".to_string()],
        "Diesel table! columns wrong: {diesel_cols:?}"
    );
    let drift_cols = columns_of(&store, "post_tags");
    assert!(
        drift_cols.contains(&"tag".to_string()),
        "drift getter columns missing: {drift_cols:?}"
    );
}
