//! T4.02.B / V32 — independent verification for stage-2 declarative ORM
//! indexing (R29): SQLAlchemy, GORM, EF Core, Laravel Eloquent and Rails
//! ActiveRecord models must land as `DbTable` nodes; lookalikes without the
//! framework's declaration markers must stay out; plain SQL DDL keeps its
//! existing coverage.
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
fn t4_02b_declarative_orm_models_become_db_tables() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, ".graphity.yaml", "repo:\n  root: .\n  default_branch: main\nstorage:\n  path: .graphity/graph.db\nlanguages: []\n");

    // Positive: explicit SQLAlchemy table name + mapped column.
    write(
        root,
        "src/models/user.py",
        r#"
from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column
from sqlalchemy import Column, String

class UserAccount(Base):
    __tablename__ = "user_accounts"

    id: Mapped[int] = mapped_column(primary_key=True)
    email = Column("email_address", String, unique=True)

class Category(Base):
    """Implicit convention: no __tablename__, has columns."""
    id = Column(Integer, primary_key=True)

class PlainHelper:
    """Adverse: no Column declarations — not a persisted model."""
    pass
"#,
    );
    // Adverse: a commented-out SQLAlchemy model must not become a table.
    write(
        root,
        "src/models/comments.py",
        r#"
# class Ghost(Base):
#     __tablename__ = "ghost_rows"
#     id = Column(Integer, primary_key=True)
"#,
    );

    // Positive: GORM struct tags + explicit TableName override.
    write(
        root,
        "src/models/user.go",
        r#"
package models

type Customer struct {
    ID        uint   `gorm:"primaryKey"`
    EmailAddr string `gorm:"column:email_addr;uniqueIndex"`
    Profile   Profile `gorm:"embedded"`
    Hidden    string `gorm:"-"`
}

func (c Customer) TableName() string {
    return "customer_tbl"
}

type Category struct {
    ID   uint   `gorm:"primaryKey"`
    Name string `gorm:"size:120"`
}

// Adverse: no gorm tags — a plain DTO struct.
type Config struct {
    Name string
}
"#,
    );

    // Positive: EF Core attribute mapping; adverse: plain class.
    write(
        root,
        "src/Models/Models.cs",
        r#"
[Table("customer_rows")]
public class Customer
{
    [Key]
    public int Id { get; set; }

    [Column("email_address")]
    public string Email { get; set; }
}

public class Category
{
    [Column("title")]
    public string Title { get; set; }
}

// Adverse: no [Table]/[Column] — not a mapped entity.
public class Helper
{
    public int Id { get; set; }
}
"#,
    );

    // Positive: Eloquent explicit table + $fillable; implicit Category;
    // adverse: class not extending Model.
    write(
        root,
        "src/Models/User.php",
        r#"
<?php

class UserAccount extends Model
{
    protected $table = 'customer_php';

    protected $fillable = ['name', 'email'];
}

class Category extends Model
{
    protected $fillable = ['title'];
}

// Adverse: not an Eloquent model.
class Helper
{
    protected $fillable = ['nope'];
}
"#,
    );

    // Positive: ActiveRecord explicit table_name; implicit Category; and the
    // authoritative schema.rb column list; adverse: non-ActiveRecord class.
    write(
        root,
        "src/models/user.rb",
        r#"
class UserAccount < ApplicationRecord
  self.table_name = 'customer_rails'
end

class Category < ApplicationRecord
end

# Adverse: plain PORO.
class Helper
end
"#,
    );
    write(
        root,
        "db/schema.rb",
        r#"
ActiveRecord::Schema.define do
  create_table "users", force: :cascade do |t|
    t.string "email", null: false
    t.integer :age
    t.index ["email"], name: "index_users_on_email"
  end
end
"#,
    );

    // Regression: plain SQL DDL keeps working alongside the ORM sources.
    write(
        root,
        "db/migrations/001_init.sql",
        "CREATE TABLE legacy_t (id INTEGER);\n",
    );

    let result = index_repository(IndexOptions::all(root)).unwrap();
    let _ = result;
    let store = Store::open(root.join(".graphity/graph.db")).unwrap();
    let tables = store.list_nodes_by_kind(NodeKind::DbTable).unwrap();
    let names: Vec<String> = tables
        .iter()
        .map(|t| t.name.clone().unwrap_or_default())
        .collect();

    let expect_present = [
        "user_accounts",  // SQLAlchemy explicit
        "categories",     // implicit convention (shared name, one node per source path)
        "customer_tbl",   // GORM TableName override
        "customer_rows",  // EF Core [Table]
        "customer_php",   // Eloquent $table
        "customer_rails", // ActiveRecord table_name
        "users",          // schema.rb DDL
        "legacy_t",       // plain SQL regression
    ];
    for expected in expect_present {
        assert!(
            names.iter().any(|n| n == expected),
            "table {expected} missing in {names:?}"
        );
    }

    // Adverse: lookalikes must not produce tables.
    for ghost in ["ghost_rows", "config", "helper", "nope"] {
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case(ghost)),
            "adverse lookalike {ghost} must not become a table: {names:?}"
        );
    }

    // Column mapping details on the representative nodes.
    let sa_cols = columns_of(&store, "user_accounts");
    assert!(
        sa_cols.contains(&"email_address".to_string()),
        "SQLAlchemy explicit column missing: {sa_cols:?}"
    );
    let gorm_cols = columns_of(&store, "customer_tbl");
    assert!(
        gorm_cols.contains(&"email_addr".to_string()),
        "GORM column tag missing: {gorm_cols:?}"
    );
    assert!(
        !gorm_cols.iter().any(|c| c == "hidden" || c == "profile"),
        "gorm:'-' / embedded fields must be skipped: {gorm_cols:?}"
    );
    let ef_cols = columns_of(&store, "customer_rows");
    assert!(
        ef_cols.contains(&"email_address".to_string()) && ef_cols.contains(&"id".to_string()),
        "EF Core column mapping wrong: {ef_cols:?}"
    );
    let php_cols = columns_of(&store, "customer_php");
    assert_eq!(
        php_cols,
        vec!["name".to_string(), "email".to_string()],
        "Eloquent $fillable columns wrong: {php_cols:?}"
    );
    let rails_cols = columns_of(&store, "users");
    assert_eq!(
        rails_cols,
        vec!["email".to_string(), "age".to_string()],
        "schema.rb columns wrong: {rails_cols:?}"
    );
}
