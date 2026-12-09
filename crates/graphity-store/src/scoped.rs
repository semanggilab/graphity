//! Source-scoped writes (T1.03, R03): namespaced identity, contribution
//! ownership, atomic batches and the per-workspace single-writer lock.

use std::fs::File;
use std::path::{Path, PathBuf};

use graphity_core::artifact_id::scoped_id;
use graphity_core::ArtifactId;
use graphity_core::{EdgeAssertion, Evidence, Node};
use rusqlite::{params, OptionalExtension};

use crate::{FulltextRow, Store, StoreError, StoreResult};

/// Everything one file of one source contributes, using source-*local* ids.
/// Edge endpoints must be local to the same source (cross-source resolution is
/// a later task).
#[derive(Debug, Clone, Default)]
pub struct SourceBatch {
    pub source_id: String,
    pub relative_path: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<EdgeAssertion>,
    pub evidence: Vec<Evidence>,
    /// Pre-tokenised FTS rows (source-local node ids), written in the same
    /// transaction as the nodes (FTS delta).
    pub fulltext: Vec<FulltextRow>,
    /// Source-local claims and evidence committed with this file's graph rows.
    pub claims: Vec<crate::reconciliation::ClaimContribution>,
}

/// Exclusive writer lock for one workspace graph (advisory, OS-level; released
/// on drop or process death). Readers are not affected (SQLite WAL).
#[derive(Debug)]
pub struct WriterLock {
    _file: File,
    path: PathBuf,
}

/// Default time a write waits for the workspace writer lock. Commits are short
/// (extraction runs outside the lock), so queueing behind another writer is
/// normal; override with `GRAPHITY_WRITER_WAIT_MS`.
pub(crate) fn default_writer_wait() -> std::time::Duration {
    let ms = std::env::var("GRAPHITY_WRITER_WAIT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(120_000);
    std::time::Duration::from_millis(ms)
}

fn lock_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut name = db_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    db_path.with_file_name(name)
}

fn lock_file(path: &Path, wait: std::time::Duration) -> StoreResult<File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            crate::private_fs::create_dir_all_private(parent).map_err(|source| {
                StoreError::CreateDir {
                    path: parent.to_path_buf(),
                    source,
                }
            })?;
        }
    }
    crate::private_fs::ensure_private_file(path).map_err(|source| StoreError::CreateDir {
        path: path.to_path_buf(),
        source,
    })?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|source| StoreError::CreateDir {
            path: path.to_path_buf(),
            source,
        })?;
    let deadline = std::time::Instant::now() + wait;
    let mut pause = std::time::Duration::from_millis(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if std::time::Instant::now() >= deadline {
                    return Err(StoreError::WriterBusy(path.to_path_buf()));
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::Error(source)) => {
                return Err(StoreError::CreateDir {
                    path: path.to_path_buf(),
                    source,
                })
            }
        }
    }
}

impl WriterLock {
    /// Take the lock for the graph database at `db_path`
    /// (`<db_path>.writer.lock`), waiting up to 2 s. A child process forked by
    /// another thread briefly holds an inherited copy of the descriptor until
    /// it execs, hence the short grace period; a genuinely busy writer still
    /// fails with [`StoreError::WriterBusy`].
    pub fn try_acquire(db_path: &Path) -> StoreResult<Self> {
        Self::acquire(db_path, std::time::Duration::from_secs(2))
    }

    /// Like [`Self::try_acquire`] but queues for up to `wait`, so several
    /// indexers can share one workspace and take turns committing.
    pub fn acquire(db_path: &Path, wait: std::time::Duration) -> StoreResult<Self> {
        let path = lock_path(db_path, ".writer.lock");
        let file = lock_file(&path, wait)?;
        Ok(Self { _file: file, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Exclusive lock for one source of one workspace graph, held for a whole
/// indexing run. It stops two runs of the *same* source from racing (a slower
/// run could otherwise overwrite newer contributions) while runs of different
/// sources proceed in parallel and only serialise on the short commit.
#[derive(Debug)]
pub struct SourceLock {
    _file: File,
}

impl SourceLock {
    pub fn acquire(db_path: &Path, source_id: &str) -> StoreResult<Self> {
        let safe: String = source_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        let path = lock_path(db_path, &format!(".source-{safe}.lock"));
        // Never queue: a second run of the same source is redundant work.
        match lock_file(&path, std::time::Duration::from_millis(0)) {
            Ok(file) => Ok(Self { _file: file }),
            Err(StoreError::WriterBusy(p)) => Err(StoreError::SourceBusy(p)),
            Err(e) => Err(e),
        }
    }
}

pub(crate) fn validate_scope(source_id: &str, relative_path: &str) -> StoreResult<()> {
    use std::path::Component;
    let bad = |m: &str| Err(StoreError::InvalidScope(m.to_string()));
    if source_id.is_empty()
        || source_id.contains("::")
        || source_id.chars().any(char::is_whitespace)
    {
        return bad("source id must be non-empty, without whitespace or `::`");
    }
    let p = Path::new(relative_path);
    if relative_path.is_empty()
        || p.is_absolute()
        || p.components().any(|c| matches!(c, Component::ParentDir))
    {
        return bad("relative path must be non-empty, relative and without `..`");
    }
    Ok(())
}

fn table_for(kind: &str) -> &'static str {
    match kind {
        "node" => "nodes",
        "edge" => "edge_assertions",
        _ => "evidence",
    }
}

type Target = (String, String); // (target_kind, target_id)

impl Store {
    /// Override how long writes queue for the workspace writer lock.
    pub fn set_writer_wait(&mut self, wait: std::time::Duration) {
        self.writer_wait = wait;
    }

    pub(crate) fn writer_lock(&self) -> StoreResult<WriterLock> {
        WriterLock::acquire(&self.path, self.writer_wait)
    }

    /// Record a source revision only after ingest observed a stable identity.
    /// An absent identity removes the previous observation. Any change bumps
    /// generation so pagination cannot reuse an older snapshot.
    pub fn set_source_revision(
        &mut self,
        source_id: &str,
        identity: Option<&str>,
    ) -> StoreResult<()> {
        validate_scope(source_id, "revision")?;
        if identity.is_some_and(|value| {
            value.len() > 4096 || serde_json::from_str::<serde_json::Value>(value).is_err()
        }) {
            return Err(StoreError::InvalidScope("invalid source revision".into()));
        }
        let _lock = self.writer_lock()?;
        self.atomic(|s| {
            let changed = match identity {
                Some(value) => s.conn.execute("INSERT INTO source_revision(source_id,identity_json) VALUES(?1,?2) ON CONFLICT(source_id) DO UPDATE SET identity_json=excluded.identity_json WHERE identity_json<>excluded.identity_json", params![source_id, value]),
                None => s.conn.execute("DELETE FROM source_revision WHERE source_id=?1", params![source_id]),
            }.map_err(StoreError::sqlite)?;
            if changed != 0 { s.bump_generation()?; }
            Ok(())
        })
    }

    /// Run `f` as one all-or-nothing unit; joins an already-open bulk session.
    pub(crate) fn atomic<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> StoreResult<T>,
    ) -> StoreResult<T> {
        let owns_tx = self.conn.is_autocommit();
        self.begin_bulk()?;
        match f(self) {
            Ok(v) => {
                if owns_tx {
                    self.commit_bulk()?;
                }
                Ok(v)
            }
            Err(e) => {
                if owns_tx {
                    let _ = self.rollback_bulk();
                }
                Err(e)
            }
        }
    }

    fn take_contributions(
        &mut self,
        source_id: &str,
        relative_path: Option<&str>,
    ) -> StoreResult<Vec<Target>> {
        let (sql_sel, sql_del) = match relative_path {
            Some(_) => (
                "SELECT target_kind, target_id FROM contribution WHERE source_id=?1 AND relative_path=?2",
                "DELETE FROM contribution WHERE source_id=?1 AND relative_path=?2",
            ),
            None => (
                "SELECT target_kind, target_id FROM contribution WHERE source_id=?1 AND ?2 IS NULL",
                "DELETE FROM contribution WHERE source_id=?1 AND ?2 IS NULL",
            ),
        };
        let mut out = Vec::new();
        {
            let mut st = self.conn.prepare(sql_sel).map_err(StoreError::sqlite)?;
            let rows = st
                .query_map(params![source_id, relative_path], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(StoreError::sqlite)?;
            for r in rows {
                out.push(r.map_err(StoreError::sqlite)?);
            }
        }
        self.conn
            .execute(sql_del, params![source_id, relative_path])
            .map_err(StoreError::sqlite)?;
        Ok(out)
    }

    /// Delete every target that no contribution row owns any more.
    fn gc_unowned(&mut self, targets: &[Target]) -> StoreResult<usize> {
        let has_fts = self.fulltext_available()?;
        let mut removed = 0usize;
        for (kind, id) in targets {
            let table = table_for(kind);
            let col = "id";
            let n = self
                .conn
                .execute(
                    &format!(
                        "DELETE FROM {table} WHERE {col}=?1 AND NOT EXISTS \
                         (SELECT 1 FROM contribution WHERE target_kind=?2 AND target_id=?1)"
                    ),
                    params![id, kind],
                )
                .map_err(StoreError::sqlite)?;
            removed += n;
            if n > 0 && kind == "node" {
                self.conn
                    .execute("DELETE FROM symbol_ranges WHERE symbol_id=?1", params![id])
                    .map_err(StoreError::sqlite)?;
                if has_fts {
                    // Rowid-targeted delete via the mapping; deleting by the
                    // UNINDEXED node_id column full-scans the FTS index.
                    self.conn
                        .execute(
                            "DELETE FROM node_fts WHERE rowid=\
                             (SELECT fts_rowid FROM fts_document WHERE node_id=?1)",
                            params![id],
                        )
                        .map_err(StoreError::sqlite)?;
                    self.conn
                        .execute("DELETE FROM fts_document WHERE node_id=?1", params![id])
                        .map_err(StoreError::sqlite)?;
                }
            }
        }
        self.cleanup_unreferenced_claims()?;
        Ok(removed)
    }

    /// Atomically replace the contribution of `(source_id, relative_path)`:
    /// ids are namespaced by `source_id`, stale rows owned only by the previous
    /// version of this file are removed, rows still owned by another file are
    /// kept. All-or-nothing.
    pub fn apply_source_batch(&mut self, batch: &SourceBatch) -> StoreResult<()> {
        let _lock = self.writer_lock()?;
        self.atomic(|s| {
            s.apply_source_batch_unlocked(batch)?;
            if !batch.claims.is_empty() {
                s.bump_generation()?;
            }
            Ok(())
        })
    }

    /// Caller must hold the workspace [`WriterLock`].
    pub(crate) fn apply_source_batch_unlocked(&mut self, batch: &SourceBatch) -> StoreResult<()> {
        validate_scope(&batch.source_id, &batch.relative_path)?;
        for n in &batch.nodes {
            n.validate().map_err(StoreError::InvalidNode)?;
        }
        let sid = batch.source_id.as_str();
        let rel = batch.relative_path.as_str();
        self.atomic(|s| {
            let old = s.take_contributions(sid, Some(rel))?;
            let mut nodes = batch.nodes.clone();
            for n in &mut nodes {
                n.id = scoped_id(sid, &n.id);
            }
            let mut edges = batch.edges.clone();
            for e in &mut edges {
                e.id = scoped_id(sid, &e.id);
                e.from_id = scoped_id(sid, &e.from_id);
                e.to_id = scoped_id(sid, &e.to_id);
            }
            let mut evidence = batch.evidence.clone();
            for ev in &mut evidence {
                ev.id = scoped_id(sid, &ev.id);
                ev.artifact_id = scoped_id(sid, &ev.artifact_id);
            }
            s.upsert_nodes_bulk(&nodes)?;
            s.upsert_edges_bulk(&edges)?;
            for ev in &evidence {
                s.upsert_evidence(ev)?;
            }
            let contrib = |kind: &str, table: &str, id: &str| -> StoreResult<()> {
                s.conn
                    .execute(
                        &format!("UPDATE {table} SET source_id=?1 WHERE id=?2"),
                        params![sid, id],
                    )
                    .map_err(StoreError::sqlite)?;
                s.conn
                    .execute(
                        "INSERT OR IGNORE INTO contribution (source_id, relative_path, target_kind, target_id) \
                         VALUES (?1,?2,?3,?4)",
                        params![sid, rel, kind, id],
                    )
                    .map_err(StoreError::sqlite)?;
                Ok(())
            };
            for n in &nodes {
                contrib("node", "nodes", n.id.as_str())?;
            }
            for e in &edges {
                contrib("edge", "edge_assertions", e.id.as_str())?;
            }
            for ev in &evidence {
                contrib("evidence", "evidence", ev.id.as_str())?;
            }
            s.gc_unowned(&old)?;
            for contribution in &batch.claims {
                if contribution.evidence.extractor_version == "resolver-v1" {
                    return Err(StoreError::InvalidClaim("resolver provenance is reserved".into()));
                }
                if contribution.evidence.source_id != sid || contribution.evidence.relative_path != rel {
                    return Err(StoreError::InvalidClaim("claim evidence does not belong to batch source/path".into()));
                }
                let mut claim = contribution.claim.clone();
                let mut evidence = contribution.evidence.clone();
                claim.subject_id = scoped_id(sid, &ArtifactId::new(&claim.subject_id)).to_string();
                claim.edge_id = claim.edge_id.as_ref().map(|id| scoped_id(sid, &ArtifactId::new(id)).to_string());
                evidence.artifact_id = scoped_id(sid, &ArtifactId::new(&evidence.artifact_id)).to_string();
                s.record_claim_unlocked(&claim, &evidence, false)?;
            }
            if !batch.fulltext.is_empty() && s.fulltext_available()? {
                // `node_id` is an FTS5 UNINDEXED column: deleting by it scans
                // the whole FTS index per row, which is the 2026-12-10
                // multi-hour ingest hang. `fts_document` maps node_id -> the
                // exact FTS rowid, so the delete targets one row and the
                // insert reuses that rowid.
                let mut next_rowid: i64 = s
                    .conn
                    .query_row(
                        "SELECT COALESCE(MAX(fts_rowid), 0) FROM fts_document",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(StoreError::sqlite)?;
                for row in &batch.fulltext {
                    if row.body.trim().is_empty() {
                        continue;
                    }
                    let id = scoped_id(sid, &ArtifactId::new(row.node_id.as_str()));
                    let previous: Option<i64> = s
                        .conn
                        .query_row(
                            "SELECT fts_rowid FROM fts_document WHERE node_id=?1",
                            params![id.as_str()],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(StoreError::sqlite)?;
                    if previous.is_none() {
                        next_rowid += 1;
                    }
                    let rowid = previous.unwrap_or(next_rowid);
                    s.conn
                        .execute("DELETE FROM node_fts WHERE rowid=?1", params![rowid])
                        .map_err(StoreError::sqlite)?;
                    s.conn
                        .execute(
                            "INSERT INTO node_fts (rowid, node_id, body) VALUES (?1, ?2, ?3)",
                            params![rowid, id.as_str(), row.body],
                        )
                        .map_err(StoreError::sqlite)?;
                    s.conn
                        .execute(
                            "INSERT INTO fts_document (node_id, fts_rowid) VALUES (?1, ?2) \
                             ON CONFLICT(node_id) DO UPDATE SET fts_rowid=excluded.fts_rowid",
                            params![id.as_str(), rowid],
                        )
                        .map_err(StoreError::sqlite)?;
                }
            }
            Ok(())
        })
    }

    /// Remove one file's contribution (file deleted). Returns the number of
    /// rows garbage-collected (rows still owned by others are preserved).
    pub fn remove_source_file(
        &mut self,
        source_id: &str,
        relative_path: &str,
    ) -> StoreResult<usize> {
        let _lock = self.writer_lock()?;
        validate_scope(source_id, relative_path)?;
        self.atomic(|s| {
            let n = s.remove_source_file_unlocked(source_id, relative_path)?;
            s.forget_manifest(source_id, Some(relative_path))?;
            s.bump_generation()?;
            Ok(n)
        })
    }

    /// Drop manifest/dependency/dirty rows of a removed file (or whole source)
    /// so the files are re-extracted if they ever come back.
    fn forget_manifest(&mut self, source_id: &str, path: Option<&str>) -> StoreResult<()> {
        for sql in [
            "DELETE FROM manifest WHERE source_id=?1 AND (?2 IS NULL OR relative_path=?2)",
            "DELETE FROM dependency WHERE source_id=?1 AND (?2 IS NULL OR dependent_path=?2)",
            "DELETE FROM dirty_journal WHERE source_id=?1 AND (?2 IS NULL OR relative_path=?2)",
        ] {
            self.conn
                .execute(sql, rusqlite::params![source_id, path])
                .map_err(StoreError::sqlite)?;
        }
        Ok(())
    }

    /// A committed change set publishes exactly one new graph generation.
    fn bump_generation(&mut self) -> StoreResult<()> {
        self.conn
            .execute(
                "UPDATE graph_state SET generation=generation+1 WHERE id=1",
                [],
            )
            .map_err(StoreError::sqlite)?;
        Ok(())
    }

    /// Caller must hold the workspace [`WriterLock`].
    pub(crate) fn remove_source_file_unlocked(
        &mut self,
        source_id: &str,
        relative_path: &str,
    ) -> StoreResult<usize> {
        validate_scope(source_id, relative_path)?;
        self.atomic(|s| {
            let old = s.take_contributions(source_id, Some(relative_path))?;
            s.gc_unowned(&old)
        })
    }

    /// Remove every contribution of a source (unregister). Destructive.
    pub fn remove_source(&mut self, source_id: &str) -> StoreResult<usize> {
        let _lock = self.writer_lock()?;
        validate_scope(source_id, "x")?;
        self.atomic(|s| {
            let old = s.take_contributions(source_id, None)?;
            let n = s.gc_unowned(&old)?;
            s.forget_manifest(source_id, None)?;
            s.conn
                .execute(
                    "DELETE FROM source_revision WHERE source_id=?1",
                    params![source_id],
                )
                .map_err(StoreError::sqlite)?;
            // History of a removed source must not outlive it (T2.04): drop its
            // snapshots, then the blobs no snapshot references any more.
            s.conn
                .execute("DELETE FROM snapshot WHERE source_id=?1", params![source_id])
                .map_err(StoreError::sqlite)?;
            s.conn
                .execute(
                    "DELETE FROM snapshot_blob WHERE blob_hash NOT IN (SELECT blob_hash FROM snapshot_entry)",
                    [],
                )
                .map_err(StoreError::sqlite)?;
            s.bump_generation()?;
            Ok(n)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphity_core::{EdgeKind, EdgeSource, EvidenceKind, NodeKind};

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn source_revision_is_idempotent_and_removed_with_its_source() {
        let (_dir, mut store) = store();
        let identity = r#"{"head":"abc","branch":"refs/heads/main"}"#;
        store.set_source_revision(A, Some(identity)).unwrap();
        let generation = store.current_generation().unwrap();
        store.set_source_revision(A, Some(identity)).unwrap();
        assert_eq!(store.current_generation().unwrap(), generation);
        store.remove_source(A).unwrap();
        let count: i64 = store
            .connection()
            .query_row(
                "SELECT count(*) FROM source_revision WHERE source_id=?1",
                [A],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(dir.path().join("graph.sqlite")).unwrap();
        s.migrate().unwrap();
        (dir, s)
    }

    fn batch(source: &str, path: &str, names: &[&str]) -> SourceBatch {
        let file = ArtifactId::new(format!("file::{path}"));
        let mut nodes = vec![Node::new(file.clone(), NodeKind::File)];
        let mut edges = Vec::new();
        for n in names {
            let id = ArtifactId::new(format!("rust::{path}::{n}"));
            nodes.push(Node::new(id.clone(), NodeKind::File));
            edges.push(EdgeAssertion::declared(
                file.clone(),
                id,
                EdgeKind::Contains,
                EdgeSource::LanguageAdapter,
            ));
        }
        SourceBatch {
            source_id: source.into(),
            relative_path: path.into(),
            nodes,
            edges,
            evidence: vec![],
            fulltext: vec![],
            claims: vec![],
        }
    }

    fn count(s: &Store, table: &str) -> i64 {
        s.connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn same_relative_path_in_two_sources_gets_distinct_ids_and_both_survive() {
        let (_d, mut s) = store();
        s.apply_source_batch(&batch(A, "src/lib.rs", &["alpha"]))
            .unwrap();
        s.apply_source_batch(&batch(B, "src/lib.rs", &["beta"]))
            .unwrap();
        let ids: Vec<String> = s
            .list_all_nodes()
            .unwrap()
            .into_iter()
            .map(|n| n.id.as_str().to_string())
            .collect();
        assert!(ids.contains(&format!("{A}::file::src/lib.rs")), "{ids:?}");
        assert!(ids.contains(&format!("{B}::file::src/lib.rs")));
        assert!(
            ids.contains(&format!("{A}::rust::src/lib.rs::alpha")),
            "A must survive B's index"
        );
        assert!(ids.contains(&format!("{B}::rust::src/lib.rs::beta")));
        assert_eq!(count(&s, "nodes"), 4);
        let owned: i64 = s
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM nodes WHERE source_id=?1",
                params![A],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(owned, 2);
    }

    #[test]
    fn reindexing_a_file_drops_only_its_stale_rows() {
        let (_d, mut s) = store();
        s.apply_source_batch(&batch(A, "src/lib.rs", &["alpha", "gone"]))
            .unwrap();
        s.apply_source_batch(&batch(A, "src/other.rs", &["keep"]))
            .unwrap();
        s.apply_source_batch(&batch(A, "src/lib.rs", &["alpha"]))
            .unwrap();
        let ids: Vec<String> = s
            .list_all_nodes()
            .unwrap()
            .into_iter()
            .map(|n| n.id.to_string())
            .collect();
        assert!(!ids.iter().any(|i| i.ends_with("::gone")), "{ids:?}");
        assert!(ids.iter().any(|i| i.ends_with("::alpha")));
        assert!(ids.iter().any(|i| i.ends_with("src/other.rs::keep")));
        assert_eq!(count(&s, "edge_assertions"), 2); // alpha + keep
    }

    #[test]
    fn deleting_a_file_preserves_rows_still_owned_by_another_file() {
        let (_d, mut s) = store();
        // two files of the same source both contribute the shared evidence row
        let ev = |path: &str| {
            let mut b = batch(A, path, &[]);
            b.evidence.push(Evidence {
                id: ArtifactId::new("ev::shared"),
                artifact_id: ArtifactId::new("file::shared"),
                kind: EvidenceKind::Import,
                path: None,
                start_line: None,
                end_line: None,
                snippet: None,
                hash: None,
                metadata_json: None,
            });
            b
        };
        s.apply_source_batch(&ev("a.rs")).unwrap();
        s.apply_source_batch(&ev("b.rs")).unwrap();
        assert_eq!(count(&s, "evidence"), 1);
        let removed = s.remove_source_file(A, "a.rs").unwrap();
        assert_eq!(count(&s, "evidence"), 1, "shared evidence must survive");
        assert_eq!(removed, 1); // only a.rs's own file node
        s.remove_source_file(A, "b.rs").unwrap();
        assert_eq!(count(&s, "evidence"), 0);
        assert_eq!(count(&s, "nodes"), 0);
        assert_eq!(count(&s, "contribution"), 0);
    }

    #[test]
    fn remove_source_only_touches_that_source() {
        let (_d, mut s) = store();
        s.apply_source_batch(&batch(A, "x.rs", &["a"])).unwrap();
        s.apply_source_batch(&batch(A, "y.rs", &["b"])).unwrap();
        s.apply_source_batch(&batch(B, "x.rs", &["c"])).unwrap();
        s.remove_source(A).unwrap();
        let ids: Vec<String> = s
            .list_all_nodes()
            .unwrap()
            .into_iter()
            .map(|n| n.id.to_string())
            .collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert!(ids.iter().all(|i| i.starts_with(B)));
    }

    #[test]
    fn a_failing_batch_is_all_or_nothing() {
        let (_d, mut s) = store();
        s.apply_source_batch(&batch(A, "src/lib.rs", &["alpha"]))
            .unwrap();
        let before = count(&s, "nodes");
        let mut bad = batch(A, "src/lib.rs", &["alpha", "beta"]);
        bad.nodes[1].start_line = Some(10);
        bad.nodes[1].end_line = Some(2); // violates the node invariant
        assert!(s.apply_source_batch(&bad).is_err());
        assert_eq!(
            count(&s, "nodes"),
            before,
            "failed batch must not change anything"
        );
        assert_eq!(count(&s, "edge_assertions"), 1);
        // the connection is usable again (no dead transaction left behind)
        s.apply_source_batch(&batch(A, "src/new.rs", &["n"]))
            .unwrap();
    }

    #[test]
    fn a_failure_midway_through_the_transaction_rolls_everything_back() {
        let (_d, mut s) = store();
        s.apply_source_batch(&batch(A, "src/lib.rs", &["alpha"]))
            .unwrap();
        // Nodes are written first; make the later edge insert abort.
        s.connection()
            .execute_batch(
                "CREATE TRIGGER boom BEFORE INSERT ON edge_assertions \
                 WHEN NEW.id LIKE '%beta%' BEGIN SELECT RAISE(ABORT,'boom'); END;",
            )
            .unwrap();
        let before_nodes = count(&s, "nodes");
        let before_contrib = count(&s, "contribution");
        assert!(s
            .apply_source_batch(&batch(A, "src/lib.rs", &["alpha", "beta"]))
            .is_err());
        assert_eq!(
            count(&s, "nodes"),
            before_nodes,
            "node writes must be rolled back"
        );
        assert_eq!(count(&s, "contribution"), before_contrib);
        let ids: Vec<String> = s
            .list_all_nodes()
            .unwrap()
            .into_iter()
            .map(|n| n.id.to_string())
            .collect();
        assert!(
            ids.iter().any(|i| i.ends_with("::alpha")),
            "old contribution intact: {ids:?}"
        );
        s.connection().execute_batch("DROP TRIGGER boom").unwrap();
        s.apply_source_batch(&batch(A, "src/lib.rs", &["alpha", "beta"]))
            .unwrap();
    }

    #[test]
    fn invalid_scope_is_rejected_before_any_write() {
        let (_d, mut s) = store();
        for (sid, path) in [
            ("", "a.rs"),
            ("a::b", "a.rs"),
            (A, ""),
            (A, "../x.rs"),
            (A, "/abs.rs"),
        ] {
            let err = s.apply_source_batch(&batch(sid, path, &["x"])).unwrap_err();
            assert!(
                matches!(err, StoreError::InvalidScope(_)),
                "{sid:?} {path:?}: {err:?}"
            );
        }
        assert_eq!(count(&s, "nodes"), 0);
    }

    #[test]
    fn writer_lock_is_exclusive_per_workspace_and_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("w1").join("graph.sqlite");
        let other = dir.path().join("w2").join("graph.sqlite");
        let first = WriterLock::try_acquire(&db).unwrap();
        assert!(matches!(
            WriterLock::try_acquire(&db),
            Err(StoreError::WriterBusy(_))
        ));
        assert!(StoreError::WriterBusy(db.clone()).is_retryable());
        let _w2 = WriterLock::try_acquire(&other).unwrap(); // other workspace unaffected
        drop(first);
        WriterLock::try_acquire(&db).unwrap();
    }

    #[test]
    fn upgrade_from_schema_v5_preserves_legacy_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.sqlite");
        {
            let mut conn = rusqlite::Connection::open(&path).unwrap();
            let first_five: Vec<_> = crate::migrations::MIGRATIONS[..5].to_vec();
            crate::migrations::apply_list(&mut conn, &first_five).unwrap();
            conn.execute(
                "INSERT INTO nodes (id, kind) VALUES ('legacy::1','file')",
                [],
            )
            .unwrap();
        }
        let mut s = Store::open(&path).unwrap();
        s.migrate().unwrap();
        let sid: Option<String> = s
            .connection()
            .query_row(
                "SELECT source_id FROM nodes WHERE id='legacy::1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sid, None);
        s.apply_source_batch(&batch(A, "a.rs", &["x"])).unwrap();
        assert_eq!(count(&s, "nodes"), 3);
    }
}
