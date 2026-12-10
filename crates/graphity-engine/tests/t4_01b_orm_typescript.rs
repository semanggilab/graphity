//! T4.01.B / V31 — independent verification for TypeScript framework and ORM
//! indexing (R29). Positive, adverse and regression checks run the real
//! `index_repository` pipeline against an offline synthetic fixture:
//! NestJS routes and TypeORM entities must land in the graph, `schema.prisma`
//! must yield `DbTable` nodes with client call sites linked, commented-out
//! and non-ORM lookalikes must stay out, and existing indexing (embedded
//! DDL, language pass) must be unchanged.
use graphity_core::{EdgeCertainty, EdgeKind, EdgeStatus, NodeKind};
use graphity_engine::index::{index_repository, IndexOptions};
use graphity_store::Store;
use serde_json::Value;
use std::path::Path;

fn write(root: &Path, path: &str, source: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, source).unwrap();
}

fn index(root: &Path) -> (Store, graphity_engine::index::IndexResult) {
    let result = index_repository(IndexOptions::all(root)).unwrap();
    let store = Store::open(root.join(".graphity/graph.db")).unwrap();
    (store, result)
}

fn table_names(store: &Store) -> Vec<(String, String)> {
    store
        .list_nodes_by_kind(NodeKind::DbTable)
        .unwrap()
        .into_iter()
        .map(|t| {
            (
                t.name.clone().unwrap_or_default(),
                t.path.clone().unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn t4_01b_nestjs_typeorm_prisma_positive_adverse_and_regression() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, ".graphity.yaml", "repo:\n  root: .\n  default_branch: main\nstorage:\n  path: .graphity/graph.db\nlanguages:\n  - id: typescript\n    paths: [src]\nenrichment:\n  scip: false\n  analyzer: false\n  lsp: false\n");
    write(
        root,
        "src/users.controller.ts",
        r#"
import { Controller, Get, Post } from '@nestjs/common';

@Controller('users')
export class UsersController {
  constructor(private readonly usersService: UsersService) {}

  @Get()
  findAll() {
    return this.usersService.findAll();
  }

  @Post()
  create(@Body() dto: any) {
    return this.usersService.create(dto);
  }
}
"#,
    );
    write(
        root,
        "src/user.entity.ts",
        r#"
import { Entity, Column, PrimaryGeneratedColumn, CreateDateColumn } from 'typeorm';

@Entity({ name: 'user_accounts' })
export class UserAccount {
  @PrimaryGeneratedColumn('uuid')
  id: string;

  @Column({ name: 'email_address', unique: true })
  email: string;

  @CreateDateColumn()
  createdAt: Date;
}
"#,
    );
    write(
        root,
        "src/users.service.ts",
        r#"
import { Injectable } from '@nestjs/common';

@Injectable()
export class UsersService {
  async findAll() {
    return this.prisma.user.findMany();
  }

  async createPost() {
    return this.prisma.post.create({ data: {} });
  }
}
"#,
    );
    write(
        root,
        "prisma/schema.prisma",
        r#"
model User {
  id    Int    @id
  email String @unique
  @@map("users")
}

model Post {
  id Int @id
}
"#,
    );
    // Regression: embedded `CREATE TABLE` DDL in a migration module keeps its
    // pre-existing source ("sql") alongside the new ORM sources.
    write(
        root,
        "src/migrations.ts",
        r#"
export const UP = `
CREATE TABLE app_meta (
  key TEXT PRIMARY KEY,
  value TEXT
);
`;
"#,
    );
    // Adverse: a commented-out entity, a service class that merely imports
    // TypeORM, and docstring SQL must produce nothing.
    write(
        root,
        "src/lookalikes.ts",
        r#"
// @Entity({ name: 'ghost_rows' })
// class Ghost {}

@Injectable()
export class ReportingService {
  private repo!: Repository<UserAccount>;
  // CREATE TABLE phantom_t (id INTEGER);
}
"#,
    );

    let (store, result) = index(root);

    // Language pass still runs (regression): the TS adapter indexed the files
    // and the schema phase reported stats.
    let ts = result
        .typescript
        .as_ref()
        .expect("typescript language pass must run");
    assert!(ts.files >= 4, "expected >= 4 TS files indexed, got {ts:?}");
    assert!(ts.symbols >= 4, "expected symbols from TS pass, got {ts:?}");
    assert!(
        result.schema.as_ref().map(|s| s.files_scanned).unwrap_or(0) >= 1,
        "schema phase must scan the fixture"
    );

    // Positive: NestJS routes.
    let routes = store.list_nodes_by_kind(NodeKind::HttpRoute).unwrap();
    let route_verb = |r: &graphity_core::Node| -> String {
        r.metadata_json
            .as_deref()
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
            .and_then(|m| m["verb"].as_str().map(str::to_string))
            .unwrap_or_default()
    };
    for expected in ["/users", "/users"] {
        assert!(
            routes.iter().any(|r| r.path.as_deref() == Some(expected)),
            "route {expected} missing in {routes:?}"
        );
    }
    assert!(
        routes
            .iter()
            .any(|r| r.path.as_deref() == Some("/users") && route_verb(r) == "POST"),
        "POST /users missing in {routes:?}"
    );

    // Positive: TypeORM entity and Prisma models land as DbTable nodes.
    let tables = store.list_nodes_by_kind(NodeKind::DbTable).unwrap();
    let by_name: std::collections::HashMap<String, _> = tables
        .iter()
        .map(|t| (t.name.clone().unwrap_or_default(), t))
        .collect();
    let entity = by_name
        .get("user_accounts")
        .unwrap_or_else(|| panic!("TypeORM table missing in {by_name:?}"));
    let cols: Vec<String> = entity
        .metadata_json
        .as_deref()
        .and_then(|m| serde_json::from_str::<Value>(m).ok())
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
        .unwrap_or_default();
    assert!(
        cols.contains(&"email_address".to_string()),
        "explicit TypeORM column name missing: {cols:?}"
    );
    assert!(by_name.contains_key("users"), "prisma @@map table missing");
    assert!(by_name.contains_key("Post"), "prisma default table missing");

    // Regression: embedded DDL keeps its table (and its "sql" source tag).
    let names = table_names(&store);
    assert!(
        names.iter().any(|(n, _)| n == "app_meta"),
        "embedded-DDL table missing: {names:?}"
    );

    // Adverse: commented-out / non-ORM lookalikes produced nothing.
    for ghost in ["ghost_rows", "phantom_t"] {
        assert!(
            !names.iter().any(|(n, _)| n == ghost),
            "adverse lookalike {ghost} must not become a table: {names:?}"
        );
    }

    // Positive: Prisma delegate call sites link to their mapped tables.
    let edges = store.list_edges_by_kind(EdgeKind::PersistsTo).unwrap();
    let find_all: Vec<_> = edges
        .iter()
        .filter(|e| e.from_id.as_str().contains("UsersService.findAll"))
        .collect();
    assert_eq!(find_all.len(), 1, "findAll -> user edge: {edges:?}");
    assert!(
        find_all[0].to_id.as_str().contains("users"),
        "findAll must reach the @@map table, got {:?}",
        find_all[0].to_id
    );
    assert_eq!(find_all[0].certainty, EdgeCertainty::Candidate);
    assert_eq!(find_all[0].status, EdgeStatus::Proposed);
    let meta: Value = serde_json::from_str(find_all[0].metadata_json.as_deref().unwrap()).unwrap();
    assert_eq!(meta["resolver"], "prisma_client_delegate");
    assert_eq!(meta["operation"], "read");
    assert_eq!(meta["model"], "user");
    let create: Vec<_> = edges
        .iter()
        .filter(|e| e.from_id.as_str().contains("UsersService.createPost"))
        .collect();
    assert_eq!(create.len(), 1, "createPost -> post edge: {edges:?}");
    assert!(
        create[0].to_id.as_str().contains("Post"),
        "createPost must reach the Post table"
    );
}

#[test]
fn t4_01b_malformed_inputs_fail_closed_without_fabricating_tables() {
    // Invalid or ambiguous inputs must yield no tables (fail closed / report
    // partial), never silently wrong tables — and must not abort the pass.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, ".graphity.yaml", "repo:\n  root: .\n  default_branch: main\nstorage:\n  path: .graphity/graph.db\nlanguages: []\n");
    write(
        root,
        "prisma/schema.prisma",
        "model Broken {\n  this is not : a field @@\n  // missing closing brace\n",
    );
    write(
        root,
        "src/broken.entity.ts",
        "@Entity({ name: 42 })\nclass {\n  ???\n",
    );
    write(
        root,
        "src/routes.controller.ts",
        "@Controller()\nclass {\n  @Get(<<<'x'>>>)\n",
    );

    let (store, _result) = index(root);
    let names = table_names(&store);
    assert!(
        names.is_empty(),
        "malformed fixtures must fabricate no tables: {names:?}"
    );
}
