//! SQLite schema migrations.
//!
//! The migration list is ordered and append-only. Each entry is identified by
//! a stable integer `version`. `schema_version(version PRIMARY KEY, applied_at)`
//! records which migrations have run, making the apply step idempotent.

use rusqlite::{params, Connection};

use crate::{StoreError, StoreResult};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Migration {
    pub(crate) version: i32,
    pub(crate) sql: &'static str,
}

/// Full migration list for MVP-0. New schema changes append a new entry; do
/// not edit or remove existing entries — that would break already-initialised
/// repositories.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("./migrations_sql/001_initial.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("./migrations_sql/002_edge_indexes.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("./migrations_sql/003_fulltext.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("./migrations_sql/004_edge_order_indexes.sql"),
    },
    Migration {
        version: 5,
        sql: include_str!("./migrations_sql/005_schema_cleanup.sql"),
    },
    Migration {
        version: 6,
        sql: include_str!("./migrations_sql/006_source_scope.sql"),
    },
    Migration {
        version: 7,
        sql: include_str!("./migrations_sql/007_incremental.sql"),
    },
    Migration {
        version: 8,
        sql: include_str!("./migrations_sql/008_stat_and_cache.sql"),
    },
    Migration {
        version: 9,
        sql: include_str!("./migrations_sql/009_resolution.sql"),
    },
    Migration {
        version: 10,
        sql: include_str!("./migrations_sql/010_claims.sql"),
    },
    Migration {
        version: 11,
        sql: include_str!("./migrations_sql/011_source_revision.sql"),
    },
    Migration {
        version: 12,
        sql: include_str!("./migrations_sql/012_snapshot.sql"),
    },
    Migration {
        version: 13,
        sql: include_str!("./migrations_sql/013_job_metrics.sql"),
    },
    Migration {
        version: 14,
        sql: include_str!("./migrations_sql/014_fts_document_map.sql"),
    },
];

pub(crate) fn apply_all(conn: &mut Connection) -> StoreResult<()> {
    apply_list(conn, MIGRATIONS)
}

/// Apply an explicit, ordered migration list. `apply_all` calls this with the
/// real [`MIGRATIONS`]; tests call it with synthetic lists (including a
/// deliberately-broken entry) to exercise the rollback / partial-apply paths
/// without mutating the shipping migration set (#235).
pub(crate) fn apply_list(conn: &mut Connection, migrations: &[Migration]) -> StoreResult<()> {
    // #202: store every timestamp as RFC3339 UTC (`…T…Z`), not
    // `datetime('now')`'s space-separated form. The default covers fresh DBs;
    // the INSERT below sets it explicitly so even a DB created by an older
    // binary (whose column default was the space form) records new rows in the
    // canonical format.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_version (\
            version INTEGER PRIMARY KEY,\
            applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))\
         )",
    )
    .map_err(|source| StoreError::Migration { version: 0, source })?;

    // Forward-compat guard: if this database records a version newer than the
    // newest migration this build knows, it was written by a future binary.
    // Its schema may have shapes (columns, tables) we don't understand, so a
    // downgraded binary must fail loudly instead of silently operating on a
    // future schema and corrupting data or mis-reading rows (#153).
    let supported = migrations.iter().map(|m| m.version).max().unwrap_or(0);
    let db_max: Option<i32> = conn
        .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
            row.get::<_, Option<i32>>(0)
        })
        .map_err(|source| StoreError::Migration { version: 0, source })?;
    if let Some(found) = db_max {
        if found > supported {
            return Err(StoreError::SchemaTooNew { found, supported });
        }
    }

    for migration in migrations {
        let version = migration.version;
        // Fast path: skip versions already recorded without taking a write
        // lock, so read-mostly opens (and the common "nothing to do" case) stay
        // cheap.
        if version_applied(conn, version)? {
            continue;
        }

        // #216: take the write lock *before* applying. Two `graphity index`
        // processes opening the same fresh DB both pass the read-only check
        // above, then race on the `INSERT … schema_version`; with a plain
        // DEFERRED transaction the loser hit a PRIMARY KEY conflict (surfaced as
        // a `Migration` error) or re-ran the DDL. `BEGIN IMMEDIATE` acquires the
        // write lock up front, so the two are serialised by SQLite's
        // `busy_timeout`; whoever loses the race then re-checks inside the
        // transaction, sees the version already recorded, and skips — no
        // conflict, no double-applied DDL.
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|source| StoreError::Migration { version, source })?;
        if version_applied(&tx, version)? {
            // A concurrent process applied it while we waited for the lock.
            // Nothing was written in this transaction, so a commit is a no-op.
            tx.commit()
                .map_err(|source| StoreError::Migration { version, source })?;
            continue;
        }
        tx.execute_batch(migration.sql)
            .map_err(|source| StoreError::Migration { version, source })?;
        tx.execute(
            "INSERT INTO schema_version(version, applied_at) \
             VALUES (?1, strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
            params![version],
        )
        .map_err(|source| StoreError::Migration { version, source })?;
        tx.commit()
            .map_err(|source| StoreError::Migration { version, source })?;
    }

    Ok(())
}

/// Whether `version` is already recorded in `schema_version`. Takes anything
/// that derefs to a [`Connection`] (a borrowed connection or an open
/// `Transaction`) so the same check serves the lock-free fast path and the
/// in-transaction recheck (#216).
fn version_applied(conn: &Connection, version: i32) -> StoreResult<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_version WHERE version = ?1)",
        params![version],
        |row| row.get::<_, i32>(0).map(|v| v == 1),
    )
    .map_err(|source| StoreError::Migration { version, source })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn applied_versions(conn: &Connection) -> Vec<i32> {
        let mut stmt = conn
            .prepare("SELECT version FROM schema_version ORDER BY version")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, i32>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            params![name],
            |r| r.get::<_, i32>(0).map(|v| v == 1),
        )
        .unwrap()
    }

    #[test]
    fn apply_list_rolls_back_failed_migration_and_does_not_advance_version() {
        // #235: a migration whose batch fails mid-way must (a) leave its own
        // partial DDL rolled back, (b) NOT record its version, and (c) keep the
        // previously-applied migration intact — each migration runs in its own
        // transaction.
        let mut conn = Connection::open_in_memory().unwrap();
        let migrations = [
            Migration {
                version: 1,
                sql: "CREATE TABLE alpha (id TEXT);",
            },
            Migration {
                version: 2,
                // First statement succeeds, second references a missing table
                // so `execute_batch` errors → the whole v2 transaction rolls
                // back (beta must not survive).
                sql: "CREATE TABLE beta (id TEXT); INSERT INTO does_not_exist VALUES (1);",
            },
        ];

        let err = apply_list(&mut conn, &migrations).expect_err("v2 must fail");
        assert!(
            matches!(err, StoreError::Migration { version: 2, .. }),
            "expected Migration{{version:2}}, got {err:?}"
        );

        // (b) only v1 is recorded; the failed v2 did not advance the version.
        assert_eq!(applied_versions(&conn), vec![1]);
        // (c) v1's table survives; (a) v2's partial table was rolled back.
        assert!(
            table_exists(&conn, "alpha"),
            "committed v1 table must survive"
        );
        assert!(
            !table_exists(&conn, "beta"),
            "failed v2 DDL must be rolled back, not left half-applied"
        );
    }

    #[test]
    fn migration_14_backfills_fts_mapping_and_dedupes_rows() {
        // A database at version 13 with pre-existing FTS content (including a
        // historical double-insert of one node_id) must migrate cleanly: every
        // node_id maps to exactly one FTS row (MIN rowid wins) and the
        // duplicate FTS row is removed.
        let mut conn = Connection::open_in_memory().unwrap();
        apply_list(&mut conn, &MIGRATIONS[..13]).unwrap();
        for (rowid, node_id, body) in [
            (101, "docsec::a.md", "first alpha"),
            (202, "docsec::a.md", "duplicate alpha"),
            (303, "docsec::b.md", "beta body"),
        ] {
            conn.execute(
                "INSERT INTO node_fts (rowid, node_id, body) VALUES (?1, ?2, ?3)",
                rusqlite::params![rowid, node_id, body],
            )
            .unwrap();
        }

        apply_list(&mut conn, MIGRATIONS).unwrap();

        let (mapped, fts_rows): (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM fts_document), (SELECT COUNT(*) FROM node_fts)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(mapped, 2);
        assert_eq!(fts_rows, 2, "the duplicate FTS row must be removed");
        let a_rowid: i64 = conn
            .query_row(
                "SELECT fts_rowid FROM fts_document WHERE node_id='docsec::a.md'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(a_rowid, 101, "MIN(rowid) wins the dedupe");
    }

    #[test]
    fn apply_list_resumes_without_reapplying_already_applied_versions() {
        // #235: version-jump / resume. A DB stuck at version 1 (only 001
        // applied) reopened by a newer binary must apply 2 and 3 and skip 1 —
        // and a third pass must be a no-op (idempotent).
        let mut conn = Connection::open_in_memory().unwrap();

        apply_list(&mut conn, &MIGRATIONS[..1]).unwrap();
        assert_eq!(applied_versions(&conn), vec![1]);

        apply_list(&mut conn, MIGRATIONS).unwrap();
        assert_eq!(
            applied_versions(&conn),
            (1..=i32::try_from(MIGRATIONS.len()).unwrap()).collect::<Vec<i32>>()
        );
        assert!(
            table_exists(&conn, "node_fts"),
            "003 FTS table applied on resume"
        );

        // Idempotent third pass.
        apply_list(&mut conn, MIGRATIONS).unwrap();
        assert_eq!(
            applied_versions(&conn),
            (1..=i32::try_from(MIGRATIONS.len()).unwrap()).collect::<Vec<i32>>()
        );
    }

    #[test]
    fn migration_011_upgrades_v10_and_preserves_existing_state() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_list(&mut conn, &MIGRATIONS[..10]).unwrap();
        conn.execute("INSERT INTO nodes(id,kind) VALUES('legacy-011','file')", [])
            .unwrap();
        apply_all(&mut conn).unwrap();
        assert!(table_exists(&conn, "source_revision"));
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM nodes WHERE id='legacy-011'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            applied_versions(&conn).last(),
            Some(&i32::try_from(MIGRATIONS.len()).unwrap())
        );
    }

    #[test]
    fn migration_011_failure_rolls_back_and_can_be_retried() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_list(&mut conn, &MIGRATIONS[..10]).unwrap();
        const FAIL: &str = concat!(
            include_str!("./migrations_sql/011_source_revision.sql"),
            "\nINSERT INTO nonexistent_table VALUES(1);"
        );
        assert!(apply_list(
            &mut conn,
            &[Migration {
                version: 11,
                sql: FAIL
            }]
        )
        .is_err());
        assert!(!table_exists(&conn, "source_revision"));
        assert_eq!(applied_versions(&conn).last(), Some(&10));
        apply_all(&mut conn).unwrap();
        assert!(table_exists(&conn, "source_revision"));
    }

    #[test]
    fn migration_010_upgrades_v9_preserves_nodes_and_enforces_new_foreign_keys() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        apply_list(&mut conn, &MIGRATIONS[..9]).unwrap();
        conn.execute("INSERT INTO nodes(id,kind) VALUES('legacy','file')", [])
            .unwrap();
        apply_list(&mut conn, &MIGRATIONS[..10]).unwrap();
        let kept: i64 = conn
            .query_row("SELECT count(*) FROM nodes WHERE id='legacy'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(kept, 1);
        assert!(table_exists(&conn, "graph_claim"));
        assert!(table_exists(&conn, "claim_review"));
        assert!(conn
            .execute(
                "INSERT INTO claim_evidence(claim_id,evidence_id) VALUES('missing','missing')",
                []
            )
            .is_err());
        assert_eq!(applied_versions(&conn).last(), Some(&10));
    }

    #[test]
    fn migration_010_failure_rolls_back_and_can_be_retried() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        apply_list(&mut conn, &MIGRATIONS[..9]).unwrap();
        const FAILED_SQL: &str = concat!(
            include_str!("./migrations_sql/010_claims.sql"),
            "\nINSERT INTO nonexistent_table VALUES (1);"
        );
        let failing = [Migration {
            version: 10,
            sql: FAILED_SQL,
        }];
        assert!(apply_list(&mut conn, &failing).is_err());
        assert!(!table_exists(&conn, "graph_claim"));
        assert_eq!(applied_versions(&conn).last(), Some(&9));
        apply_list(&mut conn, &MIGRATIONS[..10]).unwrap();
        assert!(table_exists(&conn, "graph_claim"));
        assert_eq!(applied_versions(&conn).last(), Some(&10));
    }

    /// #216: two processes migrating the *same fresh database* at once must not
    /// conflict. Each thread opens its own connection (with a busy_timeout, as
    /// `Store::open` does) and races into `apply_all` behind a barrier. The fix
    /// (`BEGIN IMMEDIATE` + in-transaction recheck) is timing-independent, so
    /// every round must end with exactly the full migration set applied once —
    /// no `PRIMARY KEY` conflict, no half-applied schema. Looped to widen the
    /// window; before the fix this raced to a `Migration` error.
    #[test]
    fn concurrent_apply_all_on_a_fresh_db_does_not_conflict() {
        use std::sync::{Arc, Barrier};
        use std::time::Duration;

        const THREADS: usize = 6;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.db");

        for round in 0..40 {
            // Start each round from a clean database file.
            let _ = std::fs::remove_file(&db);
            let _ = std::fs::remove_file(db.with_extension("db-wal"));
            let _ = std::fs::remove_file(db.with_extension("db-shm"));

            let barrier = Arc::new(Barrier::new(THREADS));
            let handles: Vec<_> = (0..THREADS)
                .map(|_| {
                    let db = db.clone();
                    let barrier = Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        let mut conn = Connection::open(&db).unwrap();
                        conn.busy_timeout(Duration::from_secs(10)).unwrap();
                        barrier.wait();
                        apply_all(&mut conn)
                    })
                })
                .collect();

            for h in handles {
                let r = h.join().unwrap();
                assert!(
                    r.is_ok(),
                    "round {round}: concurrent migrate must not conflict: {r:?}"
                );
            }

            // `version` is the PRIMARY KEY, so a duplicate INSERT would already
            // have errored above; this confirms the full set landed exactly once
            // and the last migration's schema object exists.
            let conn = Connection::open(&db).unwrap();
            assert_eq!(
                applied_versions(&conn),
                (1..=i32::try_from(MIGRATIONS.len()).unwrap()).collect::<Vec<i32>>(),
                "round {round}"
            );
            assert!(table_exists(&conn, "node_fts"), "round {round}");
        }
    }

    /// `YYYY-MM-DDTHH:MM:SSZ` — RFC3339 UTC, dependency-free shape check.
    fn is_rfc3339_utc(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() == 20
            && b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b'T'
            && b[13] == b':'
            && b[16] == b':'
            && b[19] == b'Z'
            && b.iter()
                .enumerate()
                .all(|(i, &c)| matches!(i, 4 | 7 | 10 | 13 | 16 | 19) || c.is_ascii_digit())
    }

    fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
        // PRAGMA table_info: cid(0), name(1), type(2), … — index 1 is the name.
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        names.iter().any(|c| c == column)
    }

    /// #151/#152/#188/#190: migration 005 drops the never-written `source_hash`
    /// / `index_generation` columns from `nodes` and `edge_assertions` (table
    /// rebuild, since SQLite < 3.35 has no DROP COLUMN) and drops the dead
    /// `slice_cache` table. Written TDD-first: this test fails until 005 lands.
    #[test]
    fn migration_005_drops_dead_columns_and_slice_cache_while_keeping_data() {
        let mut conn = Connection::open_in_memory().unwrap();

        // (1) Seed a v4-schema database: only migrations 1–4 applied, so the
        // old `source_hash` / `index_generation` columns still exist.
        apply_list(&mut conn, &MIGRATIONS[..4]).unwrap();
        for (table, col) in [
            ("nodes", "source_hash"),
            ("nodes", "index_generation"),
            ("edge_assertions", "source_hash"),
            ("edge_assertions", "index_generation"),
        ] {
            assert!(
                column_exists(&conn, table, col),
                "v4 schema must still define {table}.{col}"
            );
        }
        assert!(table_exists(&conn, "slice_cache"), "v4 has slice_cache");

        // (2) Write real rows carrying the soon-to-be-dropped columns plus
        // distinctive data in preserved columns, so we can prove the rebuild
        // keeps the data and only drops the two columns.
        conn.execute(
            "INSERT INTO nodes (id, kind, path, name, source_hash, index_generation) \
             VALUES ('n1', 'file', 'lib/a.dart', 'a.dart', 'node-hash', 5)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO edge_assertions \
             (id, from_id, to_id, kind, source, certainty, status, confidence, \
              source_hash, index_generation) \
             VALUES ('e1', 'a', 'b', 'contains', 'filesystem', 'fact', 'confirmed', 1.0, \
                     'edge-hash', 6)",
            [],
        )
        .unwrap();

        // (3) Apply the full migration set — this is where 005 runs.
        apply_list(&mut conn, MIGRATIONS).unwrap();
        assert_eq!(
            applied_versions(&conn),
            (1..=i32::try_from(MIGRATIONS.len()).unwrap()).collect::<Vec<i32>>(),
            "005 must be recorded"
        );

        // (4) The dead columns are gone from both rebuilt tables.
        for (table, col) in [
            ("nodes", "source_hash"),
            ("nodes", "index_generation"),
            ("edge_assertions", "source_hash"),
            ("edge_assertions", "index_generation"),
        ] {
            assert!(
                !column_exists(&conn, table, col),
                "005 must drop {table}.{col}"
            );
        }

        // (5) Preserved data survived the rebuild (rows + their kept columns).
        let (path, name): (String, String) = conn
            .query_row("SELECT path, name FROM nodes WHERE id = 'n1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(path, "lib/a.dart");
        assert_eq!(name, "a.dart");
        let (count, conf): (i64, f64) = conn
            .query_row(
                "SELECT COUNT(*), confidence FROM edge_assertions WHERE id = 'e1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(count, 1, "edge row survived rebuild");
        assert_eq!(conf, 1.0);

        // (6) The dead `slice_cache` table is gone (#151).
        assert!(
            !table_exists(&conn, "slice_cache"),
            "005 must DROP slice_cache"
        );

        // (7) Idempotent: a second full apply is a no-op (005 already recorded).
        apply_list(&mut conn, MIGRATIONS).unwrap();
        assert_eq!(
            applied_versions(&conn),
            (1..=i32::try_from(MIGRATIONS.len()).unwrap()).collect::<Vec<i32>>()
        );
        assert!(!column_exists(&conn, "nodes", "source_hash"));
        assert!(column_exists(&conn, "nodes", "source_id"));
        assert!(!table_exists(&conn, "slice_cache"));
    }

    #[test]
    fn apply_list_records_applied_at_as_rfc3339_utc() {
        // #202: every timestamp the store writes is RFC3339 UTC (`…T…Z`).
        // `applied_at` must match, not `datetime('now')`'s space-separated
        // `YYYY-MM-DD HH:MM:SS`, so the schema speaks one time format.
        let mut conn = Connection::open_in_memory().unwrap();
        apply_list(&mut conn, MIGRATIONS).unwrap();

        let stamps: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT applied_at FROM schema_version ORDER BY version")
                .unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        assert_eq!(
            stamps.len(),
            MIGRATIONS.len(),
            "one stamp per applied migration"
        );
        for s in &stamps {
            assert!(
                is_rfc3339_utc(s),
                "applied_at {s:?} must be RFC3339 UTC like 2026-06-13T12:00:00Z"
            );
        }
    }
}
