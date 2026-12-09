//! Historical snapshots (T2.04, R16): immutable, content-addressed captures of
//! one source's indexed graph.
//!
//! * A snapshot is a manifest `path -> content hash -> blob hash`; blobs are the
//!   canonical-JSON per-file graph contribution addressed by SHA-256, so files
//!   that did not change between snapshots are stored once.
//! * Snapshots never feed the live graph. Historical queries and restore
//!   materialize a snapshot into a *separate* store; diffs compare blobs.
//! * Retention keeps pinned snapshots and the newest N per source; GC deletes
//!   only blobs that no remaining snapshot references.
//! * Files whose last extraction failed (`dirty_journal`) are counted as stale
//!   in the snapshot; a snapshot is never presented as fully fresh then.
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, types::ValueRef, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{scoped::validate_scope, Store, StoreError, StoreResult};

/// Per-file blob size cap: a larger contribution fails closed.
pub const MAX_BLOB_BYTES: usize = 16 * 1024 * 1024;
/// Entries per snapshot cap.
pub const MAX_SNAPSHOT_FILES: usize = 200_000;
const DIFF_LIST_CAP: usize = 200;

/// Table -> (selector column in `ids`-driven export). Fixed whitelist; table and
/// column names are never taken from blob content without validation.
const TABLES: &[&str] = &[
    "nodes",
    "edge_assertions",
    "reference",
    "evidence",
    "graph_claim",
    "claim_evidence",
    "node_fts",
    "contribution",
    "manifest",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub id: String,
    pub source_id: String,
    pub label: String,
    pub revision: Option<String>,
    pub generation: i64,
    pub file_count: i64,
    pub stale_files: i64,
    pub manifest_hash: String,
    pub pinned: bool,
    pub created_at: String,
}

impl SnapshotInfo {
    /// True when some file's last extraction had failed at capture time.
    pub fn partial(&self) -> bool {
        self.stale_files > 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub files_added: Vec<String>,
    pub files_removed: Vec<String>,
    pub files_changed: Vec<String>,
    pub nodes_added: Vec<String>,
    pub nodes_removed: Vec<String>,
    pub nodes_changed: Vec<String>,
    pub edges_added: Vec<String>,
    pub edges_removed: Vec<String>,
    /// Lists are capped at 200 ids each; counts below are exact.
    pub truncated: bool,
    pub counts: BTreeMap<&'static str, usize>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GcReport {
    pub snapshots_deleted: usize,
    pub blobs_deleted: usize,
}

fn bad(m: impl Into<String>) -> StoreError {
    StoreError::InvalidScope(m.into())
}

fn js(e: serde_json::Error) -> StoreError {
    StoreError::InvalidScope(format!("snapshot json: {e}"))
}

fn validate_label(label: &str) -> StoreResult<()> {
    if label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
        return Err(bad(
            "snapshot label must be 1-128 characters without control characters",
        ));
    }
    Ok(())
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes.as_ref())
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn value_of(v: ValueRef<'_>) -> StoreResult<Value> {
    Ok(match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => Value::String(
            std::str::from_utf8(t)
                .map_err(|_| bad("non-UTF-8 text in a snapshotted row"))?
                .to_string(),
        ),
        ValueRef::Blob(_) => return Err(bad("binary column in a snapshotted row")),
    })
}

fn table_cols(conn: &rusqlite::Connection, table: &str) -> StoreResult<Vec<String>> {
    debug_assert!(TABLES.contains(&table));
    let mut st = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(StoreError::sqlite)?;
    let cols = st
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(StoreError::sqlite)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::sqlite)?;
    Ok(cols)
}

/// Export `SELECT <all cols> FROM table WHERE <where_sql>` rows, in a stable order.
fn export(
    conn: &rusqlite::Connection,
    table: &str,
    where_sql: &str,
    order: &str,
    p: &[&dyn rusqlite::ToSql],
    skip: &[&str],
) -> StoreResult<Value> {
    let cols: Vec<String> = table_cols(conn, table)?
        .into_iter()
        .filter(|c| !skip.contains(&c.as_str()))
        .collect();
    let sql = format!(
        "SELECT {} FROM {table} WHERE {where_sql} ORDER BY {order}",
        cols.join(",")
    );
    let mut st = conn.prepare(&sql).map_err(StoreError::sqlite)?;
    let n = cols.len();
    let rows = st
        .query_map(p, |r| {
            (0..n)
                .map(|i| Ok(value_of(r.get_ref(i)?)))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(StoreError::sqlite)?;
    let mut out = Vec::new();
    for row in rows {
        let row = row.map_err(StoreError::sqlite)?;
        out.push(Value::Array(
            row.into_iter().collect::<StoreResult<Vec<_>>>()?,
        ));
    }
    Ok(json!({"cols": cols, "rows": out}))
}

fn file_blob(conn: &rusqlite::Connection, source_id: &str, path: &str) -> StoreResult<String> {
    let ids = |kind: &str| -> StoreResult<String> {
        let mut st = conn
            .prepare("SELECT target_id FROM contribution WHERE source_id=?1 AND relative_path=?2 AND target_kind=?3 ORDER BY target_id")
            .map_err(StoreError::sqlite)?;
        let v = st
            .query_map(params![source_id, path, kind], |r| r.get::<_, String>(0))
            .map_err(StoreError::sqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::sqlite)?;
        serde_json::to_string(&v).map_err(js)
    };
    let (nodes, edges, evidence) = (ids("node")?, ids("edge")?, ids("evidence")?);
    let in_ids = |col: &str| format!("{col} IN (SELECT value FROM json_each(?1))");
    let mut tables = serde_json::Map::new();
    tables.insert(
        "nodes".into(),
        export(conn, "nodes", &in_ids("id"), "id", &[&nodes], &[])?,
    );
    // Resolver edges (doc mention -> symbol) are not contributions of the file
    // extractor; they belong to the document they were derived from.
    tables.insert(
        "edge_assertions".into(),
        export(
            conn,
            "edge_assertions",
            "id IN (SELECT value FROM json_each(?1)) OR (indexer=?2 AND source_file=?3 AND substr(from_id,1,instr(from_id,'::')-1)=?4)",
            "id",
            &[&edges, &crate::RESOLVER_INDEXER, &path, &source_id],
            &[],
        )?,
    );
    tables.insert(
        "reference".into(),
        export(
            conn,
            "reference",
            "from_id IN (SELECT value FROM json_each(?1))",
            "from_id, mention, kind",
            &[&nodes],
            &[],
        )?,
    );
    tables.insert(
        "evidence".into(),
        export(conn, "evidence", &in_ids("id"), "id", &[&evidence], &[])?,
    );
    tables.insert(
        "graph_claim".into(),
        export(
            conn,
            "graph_claim",
            &in_ids("subject_id"),
            "id",
            &[&nodes],
            &[],
        )?,
    );
    tables.insert(
        "claim_evidence".into(),
        export(
            conn,
            "claim_evidence",
            "claim_id IN (SELECT id FROM graph_claim WHERE subject_id IN (SELECT value FROM json_each(?1))) AND evidence_id IN (SELECT value FROM json_each(?2))",
            "claim_id, evidence_id",
            &[&nodes, &evidence],
            &[],
        )?,
    );
    tables.insert(
        "node_fts".into(),
        export(
            conn,
            "node_fts",
            &in_ids("node_id"),
            "node_id",
            &[&nodes],
            &[],
        )?,
    );
    tables.insert(
        "contribution".into(),
        export(
            conn,
            "contribution",
            "source_id=?1 AND relative_path=?2",
            "target_kind, target_id",
            &[&source_id, &path],
            &[],
        )?,
    );
    // `generation` is volatile (changes on every commit); it is not content.
    tables.insert(
        "manifest".into(),
        export(
            conn,
            "manifest",
            "source_id=?1 AND relative_path=?2",
            "relative_path",
            &[&source_id, &path],
            &["generation"],
        )?,
    );
    let blob = json!({"v": 1, "path": path, "tables": Value::Object(tables)});
    let text = serde_json::to_string(&blob).map_err(js)?;
    if text.len() > MAX_BLOB_BYTES {
        return Err(bad(format!(
            "graph contribution of `{path}` exceeds the snapshot blob limit"
        )));
    }
    Ok(text)
}

fn row_map(table: &Value) -> BTreeMap<String, String> {
    // first column is the primary id for nodes/edges
    let mut m = BTreeMap::new();
    if let Some(rows) = table.get("rows").and_then(Value::as_array) {
        for r in rows {
            if let Some(id) = r.get(0).and_then(Value::as_str) {
                m.insert(id.to_string(), r.to_string());
            }
        }
    }
    m
}

impl Store {
    fn read_snapshot(&self, key: &str) -> StoreResult<SnapshotInfo> {
        self.conn
            .query_row(
                "SELECT id,source_id,label,revision,generation,file_count,stale_files,manifest_hash,pinned,created_at \
                 FROM snapshot WHERE id=?1 OR label=?1 ORDER BY id=?1 DESC LIMIT 2",
                params![key],
                |r| {
                    Ok(SnapshotInfo {
                        id: r.get(0)?,
                        source_id: r.get(1)?,
                        label: r.get(2)?,
                        revision: r.get(3)?,
                        generation: r.get(4)?,
                        file_count: r.get(5)?,
                        stale_files: r.get(6)?,
                        manifest_hash: r.get(7)?,
                        pinned: r.get::<_, i64>(8)? != 0,
                        created_at: r.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(StoreError::sqlite)?
            .ok_or_else(|| bad(format!("snapshot `{key}` not found")))
    }

    /// Resolve a snapshot by id, or by label when unambiguous across sources.
    pub fn snapshot_get(&self, key: &str) -> StoreResult<SnapshotInfo> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM snapshot WHERE id=?1 OR label=?1",
                params![key],
                |r| r.get(0),
            )
            .map_err(StoreError::sqlite)?;
        let by_id: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM snapshot WHERE id=?1",
                params![key],
                |r| r.get(0),
            )
            .map_err(StoreError::sqlite)?;
        if by_id == 0 && n > 1 {
            return Err(bad(format!(
                "snapshot label `{key}` is ambiguous; use the id"
            )));
        }
        self.read_snapshot(key)
    }

    /// Capture the current indexed state of `source_id` as an immutable snapshot.
    /// Fails if the label already exists for that source (snapshots never change).
    pub fn snapshot_create(
        &mut self,
        source_id: &str,
        label: &str,
        revision: Option<&str>,
    ) -> StoreResult<SnapshotInfo> {
        validate_scope(source_id, "x")?;
        validate_label(label)?;
        if revision.is_some_and(|r| r.len() > 128 || r.chars().any(char::is_control)) {
            return Err(bad("invalid revision"));
        }
        let _lock = self.writer_lock()?;
        let id = self.atomic(|s| {
            let exists: bool = s
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM snapshot WHERE source_id=?1 AND label=?2)",
                    params![source_id, label],
                    |r| r.get(0),
                )
                .map_err(StoreError::sqlite)?;
            if exists {
                return Err(bad(format!("snapshot label `{label}` already exists for this source")));
            }
            let generation = s.current_generation()?;
            let files: Vec<(String, String)> = {
                let mut st = s
                    .conn
                    .prepare("SELECT relative_path, content_hash FROM manifest WHERE source_id=?1 ORDER BY relative_path LIMIT ?2")
                    .map_err(StoreError::sqlite)?;
                let v = st
                    .query_map(
                        params![source_id, i64::try_from(MAX_SNAPSHOT_FILES + 1).unwrap_or(i64::MAX)],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(StoreError::sqlite)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(StoreError::sqlite)?;
                v
            };
            if files.len() > MAX_SNAPSHOT_FILES {
                return Err(bad("source has too many files to snapshot"));
            }
            let stale: i64 = s
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM dirty_journal WHERE source_id=?1",
                    params![source_id],
                    |r| r.get(0),
                )
                .map_err(StoreError::sqlite)?;
            let mut manifest = Sha256::new();
            let mut entries = Vec::with_capacity(files.len());
            for (path, content_hash) in &files {
                let blob = file_blob(&s.conn, source_id, path)?;
                let bh = hex(blob.as_bytes());
                s.conn
                    .execute(
                        "INSERT OR IGNORE INTO snapshot_blob (blob_hash,size,payload) VALUES (?1,?2,?3)",
                        params![bh, i64::try_from(blob.len()).unwrap_or(i64::MAX), blob],
                    )
                    .map_err(StoreError::sqlite)?;
                manifest.update(format!("{path}\0{content_hash}\0{bh}\n"));
                entries.push((path.clone(), content_hash.clone(), bh));
            }
            let mh = format!("{:x}", manifest.finalize());
            let id = format!("snap-{}", &hex(format!("{source_id}\0{label}\0{generation}\0{mh}"))[..20]);
            let version: i64 = s
                .conn
                .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
                .map_err(StoreError::sqlite)?;
            s.conn
                .execute(
                    "INSERT INTO snapshot (id,source_id,label,revision,generation,file_count,stale_files,manifest_hash,schema_version) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![
                        id, source_id, label, revision, generation,
                        i64::try_from(entries.len()).unwrap_or(i64::MAX), stale, mh, version
                    ],
                )
                .map_err(StoreError::sqlite)?;
            for (p, ch, bh) in entries {
                s.conn
                    .execute(
                        "INSERT INTO snapshot_entry (snapshot_id,relative_path,content_hash,blob_hash) VALUES (?1,?2,?3,?4)",
                        params![id, p, ch, bh],
                    )
                    .map_err(StoreError::sqlite)?;
            }
            Ok(id)
        })?;
        self.read_snapshot(&id)
    }

    pub fn snapshot_list(&self, source_id: Option<&str>) -> StoreResult<Vec<SnapshotInfo>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM snapshot WHERE (?1 IS NULL OR source_id=?1) ORDER BY seq LIMIT 1001")
            .map_err(StoreError::sqlite)?;
        let ids = st
            .query_map(params![source_id], |r| r.get::<_, String>(0))
            .map_err(StoreError::sqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::sqlite)?;
        ids.iter().map(|i| self.read_snapshot(i)).collect()
    }

    /// Pin (retain through GC) or unpin a snapshot.
    pub fn snapshot_pin(&mut self, key: &str, pinned: bool) -> StoreResult<SnapshotInfo> {
        let _lock = self.writer_lock()?;
        let info = self.snapshot_get(key)?;
        self.conn
            .execute(
                "UPDATE snapshot SET pinned=?2 WHERE id=?1",
                params![info.id, i64::from(pinned)],
            )
            .map_err(StoreError::sqlite)?;
        self.read_snapshot(&info.id)
    }

    /// Delete one snapshot; pinned snapshots must be unpinned first. Blobs it
    /// alone referenced are reclaimed by [`Store::snapshot_gc`].
    pub fn snapshot_delete(&mut self, key: &str) -> StoreResult<()> {
        let _lock = self.writer_lock()?;
        let info = self.snapshot_get(key)?;
        if info.pinned {
            return Err(bad("snapshot is pinned; unpin it first"));
        }
        self.conn
            .execute("DELETE FROM snapshot WHERE id=?1", params![info.id])
            .map_err(StoreError::sqlite)?;
        Ok(())
    }

    /// Retention + garbage collection: per source keep pinned snapshots and the
    /// newest `keep_last` others, delete the rest, then delete only blobs that
    /// no remaining snapshot references.
    pub fn snapshot_gc(&mut self, keep_last: usize) -> StoreResult<GcReport> {
        let _lock = self.writer_lock()?;
        self.atomic(|s| {
            let doomed: Vec<String> = {
                let mut st = s
                    .conn
                    .prepare("SELECT id, source_id, pinned FROM snapshot ORDER BY source_id, seq DESC")
                    .map_err(StoreError::sqlite)?;
                let rows = st
                    .query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                    })
                    .map_err(StoreError::sqlite)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(StoreError::sqlite)?;
                let mut kept: BTreeMap<String, usize> = BTreeMap::new();
                let mut doomed = Vec::new();
                for (id, src, pinned) in rows {
                    if pinned != 0 {
                        continue;
                    }
                    let k = kept.entry(src).or_default();
                    if *k < keep_last {
                        *k += 1;
                    } else {
                        doomed.push(id);
                    }
                }
                doomed
            };
            for id in &doomed {
                s.conn
                    .execute("DELETE FROM snapshot WHERE id=?1", params![id])
                    .map_err(StoreError::sqlite)?;
            }
            let blobs = s
                .conn
                .execute(
                    "DELETE FROM snapshot_blob WHERE blob_hash NOT IN (SELECT blob_hash FROM snapshot_entry)",
                    [],
                )
                .map_err(StoreError::sqlite)?;
            Ok(GcReport { snapshots_deleted: doomed.len(), blobs_deleted: blobs })
        })
    }

    fn entries(&self, id: &str) -> StoreResult<BTreeMap<String, (String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT relative_path, content_hash, blob_hash FROM snapshot_entry WHERE snapshot_id=?1")
            .map_err(StoreError::sqlite)?;
        let m = st
            .query_map(params![id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                ))
            })
            .map_err(StoreError::sqlite)?
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(StoreError::sqlite)?;
        Ok(m)
    }

    /// Read a blob and verify its content address before trusting it.
    fn blob(&self, hash: &str) -> StoreResult<Value> {
        let payload: String = self
            .conn
            .query_row(
                "SELECT payload FROM snapshot_blob WHERE blob_hash=?1",
                params![hash],
                |r| r.get(0),
            )
            .optional()
            .map_err(StoreError::sqlite)?
            .ok_or_else(|| bad("snapshot blob is missing"))?;
        if hex(payload.as_bytes()) != hash {
            return Err(bad("snapshot blob failed its content-hash check"));
        }
        serde_json::from_str(&payload).map_err(js)
    }

    /// Compare two snapshots of the same source. Only files whose blob differs
    /// are loaded; counts are exact, id lists are capped.
    pub fn snapshot_diff(&self, a: &str, b: &str) -> StoreResult<SnapshotDiff> {
        let (a, b) = (self.snapshot_get(a)?, self.snapshot_get(b)?);
        if a.source_id != b.source_id {
            return Err(bad("snapshots belong to different sources"));
        }
        let (ea, eb) = (self.entries(&a.id)?, self.entries(&b.id)?);
        let mut d = SnapshotDiff::default();
        let (mut na, mut nb) = (BTreeMap::new(), BTreeMap::new());
        let (mut xa, mut xb) = (BTreeMap::new(), BTreeMap::new());
        let paths: BTreeSet<&String> = ea.keys().chain(eb.keys()).collect();
        for p in paths {
            match (ea.get(p), eb.get(p)) {
                (Some(x), Some(y)) if x.1 == y.1 => continue,
                (Some(_), None) => d.files_removed.push(p.clone()),
                (None, Some(_)) => d.files_added.push(p.clone()),
                _ => d.files_changed.push(p.clone()),
            }
            for (side, e, n, x) in [(0, &ea, &mut na, &mut xa), (1, &eb, &mut nb, &mut xb)] {
                let _ = side;
                if let Some((_, bh)) = e.get(p) {
                    let blob = self.blob(bh)?;
                    n.extend(row_map(&blob["tables"]["nodes"]));
                    x.extend(row_map(&blob["tables"]["edge_assertions"]));
                }
            }
        }
        let cap = |v: Vec<String>, t: &mut bool| {
            if v.len() > DIFF_LIST_CAP {
                *t = true;
            }
            v.into_iter().take(DIFF_LIST_CAP).collect::<Vec<_>>()
        };
        let mut t = false;
        let split = |old: &BTreeMap<String, String>, new: &BTreeMap<String, String>| {
            let added: Vec<String> = new
                .keys()
                .filter(|k| !old.contains_key(*k))
                .cloned()
                .collect();
            let removed: Vec<String> = old
                .keys()
                .filter(|k| !new.contains_key(*k))
                .cloned()
                .collect();
            let changed: Vec<String> = old
                .iter()
                .filter(|(k, v)| new.get(*k).is_some_and(|w| w != *v))
                .map(|(k, _)| k.clone())
                .collect();
            (added, removed, changed)
        };
        let (na_, nr, nc) = split(&na, &nb);
        let (ea_, er, _) = split(&xa, &xb);
        d.counts.insert("files_added", d.files_added.len());
        d.counts.insert("files_removed", d.files_removed.len());
        d.counts.insert("files_changed", d.files_changed.len());
        d.counts.insert("nodes_added", na_.len());
        d.counts.insert("nodes_removed", nr.len());
        d.counts.insert("nodes_changed", nc.len());
        d.counts.insert("edges_added", ea_.len());
        d.counts.insert("edges_removed", er.len());
        d.nodes_added = cap(na_, &mut t);
        d.nodes_removed = cap(nr, &mut t);
        d.nodes_changed = cap(nc, &mut t);
        d.edges_added = cap(ea_, &mut t);
        d.edges_removed = cap(er, &mut t);
        d.files_added = cap(std::mem::take(&mut d.files_added), &mut t);
        d.files_removed = cap(std::mem::take(&mut d.files_removed), &mut t);
        d.files_changed = cap(std::mem::take(&mut d.files_changed), &mut t);
        d.truncated = t;
        Ok(d)
    }

    /// Rebuild a snapshot's graph into `dest`, an empty, migrated store (a
    /// separate database, never the live one). Blobs are hash-verified; column
    /// names must match the destination schema.
    pub fn snapshot_materialize(&self, key: &str, dest: &mut Store) -> StoreResult<SnapshotInfo> {
        let info = self.snapshot_get(key)?;
        let populated: i64 = dest
            .conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM nodes)+(SELECT COUNT(*) FROM manifest)",
                [],
                |r| r.get(0),
            )
            .map_err(StoreError::sqlite)?;
        if populated != 0 {
            return Err(bad("materialization target must be an empty store"));
        }
        let entries = self.entries(&info.id)?;
        let mut blobs = Vec::new();
        for (_, bh) in entries.values() {
            blobs.push(self.blob(bh)?);
        }
        // Cross-file edges may reference nodes from blobs loaded later, so
        // constraints are off while loading; dangling rows (endpoints owned by
        // another source) are removed afterwards. `dest` is a throw-away store.
        dest.conn
            .execute_batch("PRAGMA foreign_keys=OFF")
            .map_err(StoreError::sqlite)?;
        let loaded = dest.atomic(|d| {
            for blob in &blobs {
                for t in TABLES {
                    let Some(tab) = blob["tables"].get(*t) else {
                        continue;
                    };
                    let cols: Vec<String> =
                        serde_json::from_value(tab["cols"].clone()).map_err(js)?;
                    let known = table_cols(&d.conn, t)?;
                    // `generation` is not exported for manifest; everything else must exist.
                    if cols.is_empty() || cols.iter().any(|c| !known.contains(c)) {
                        return Err(bad("snapshot blob does not match the schema"));
                    }
                    let mut all_cols = cols.clone();
                    let extra = *t == "manifest" && !cols.iter().any(|c| c == "generation");
                    if extra {
                        all_cols.push("generation".into());
                    }
                    let sql = format!(
                        "INSERT OR REPLACE INTO {t} ({}) VALUES ({})",
                        all_cols.join(","),
                        vec!["?"; all_cols.len()].join(",")
                    );
                    let mut st = d.conn.prepare(&sql).map_err(StoreError::sqlite)?;
                    for row in tab["rows"]
                        .as_array()
                        .ok_or_else(|| bad("malformed snapshot blob"))?
                    {
                        let cells = row
                            .as_array()
                            .ok_or_else(|| bad("malformed snapshot row"))?;
                        if cells.len() != cols.len() {
                            return Err(bad("malformed snapshot row"));
                        }
                        let mut vals: Vec<rusqlite::types::Value> = cells
                            .iter()
                            .map(|c| match c {
                                Value::Null => Ok(rusqlite::types::Value::Null),
                                Value::Number(n) if n.is_i64() => {
                                    Ok(rusqlite::types::Value::Integer(n.as_i64().unwrap_or(0)))
                                }
                                Value::Number(n) => {
                                    Ok(rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0)))
                                }
                                Value::String(s) => Ok(rusqlite::types::Value::Text(s.clone())),
                                _ => Err(bad("unsupported cell in snapshot row")),
                            })
                            .collect::<StoreResult<_>>()?;
                        if extra {
                            vals.push(rusqlite::types::Value::Integer(info.generation));
                        }
                        st.execute(rusqlite::params_from_iter(vals))
                            .map_err(StoreError::sqlite)?;
                    }
                }
            }
            d.conn
                .execute(
                    "UPDATE graph_state SET generation=?1 WHERE id=1",
                    params![info.generation],
                )
                .map_err(StoreError::sqlite)?;
            for sql in [
                "DELETE FROM edge_assertions WHERE from_id NOT IN (SELECT id FROM nodes) OR to_id NOT IN (SELECT id FROM nodes)",
                "DELETE FROM graph_claim WHERE subject_id NOT IN (SELECT id FROM nodes) OR (edge_id IS NOT NULL AND edge_id NOT IN (SELECT id FROM edge_assertions))",
                "DELETE FROM claim_evidence WHERE claim_id NOT IN (SELECT id FROM graph_claim) OR evidence_id NOT IN (SELECT id FROM evidence)",
            ] {
                d.conn.execute(sql, []).map_err(StoreError::sqlite)?;
            }
            // node_fts rows came back with fresh rowids; the mapping (node_id
            // -> rowid) that apply/GC delete through must be rebuilt to match.
            d.conn
                .execute(
                    "INSERT INTO fts_document (node_id, fts_rowid) \
                     SELECT node_id, rowid FROM node_fts \
                     WHERE true \
                     ON CONFLICT(node_id) DO UPDATE SET fts_rowid=excluded.fts_rowid",
                    [],
                )
                .map_err(StoreError::sqlite)?;
            Ok(())
        });
        // restore enforcement whatever happened
        dest.conn
            .execute_batch("PRAGMA foreign_keys=ON")
            .map_err(StoreError::sqlite)?;
        loaded?;
        Ok(info)
    }
}
