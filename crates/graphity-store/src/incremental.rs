//! File-level incremental indexing (T1.04, R04): manifest hashes, delta
//! planning (add/modify/delete/rename/no-op), dependency invalidation, a dirty
//! journal for failed extractions and FTS deltas, all committed atomically.
//!
//! Extraction runs *before* the write transaction opens (the database write
//! lock is never held while an extractor runs); the resulting batches are then
//! applied all-or-nothing and the graph generation is published once.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;

use crate::{SourceBatch, Store, StoreError, StoreResult};

/// One file found by the scanner, identified by its content hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    pub relative_path: String,
    pub content_hash: String,
    /// Stat fingerprint recorded in the manifest so a later scan can skip
    /// re-hashing (see [`StatHint`]). `None` for callers that always hash.
    pub stat: Option<FileStat>,
}

impl ScannedFile {
    pub fn new(relative_path: impl Into<String>, content_hash: impl Into<String>) -> Self {
        Self {
            relative_path: relative_path.into(),
            content_hash: content_hash.into(),
            stat: None,
        }
    }
}

/// Filesystem facts about a scanned file. `scanned_at_ns` is the wall-clock
/// time of the scan: a stat match is trusted only when the file's mtime is
/// older than that by a safety margin (racy-timestamp guard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub size: u64,
    pub mtime_ns: i64,
    pub scanned_at_ns: i64,
}

/// What the manifest remembers about a file; lets a scanner reuse the stored
/// content hash instead of re-reading unchanged files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatHint {
    pub content_hash: String,
    pub fingerprint: String,
    pub stat: FileStat,
}

/// What an update must do. All lists are sorted (deterministic).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Delta {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    /// `(from, to)`: a unique deleted+added pair with identical content. The
    /// graph still re-keys (ids contain the path); this is reported, never
    /// inferred from names, and ambiguous matches stay add + delete.
    pub renamed: Vec<(String, String)>,
    pub unchanged: Vec<String>,
    /// Unchanged files that must be re-extracted: dependents of changed inputs
    /// and files left dirty by an earlier failure.
    pub invalidated: Vec<String>,
}

impl Delta {
    pub fn is_noop(&self) -> bool {
        self.added.is_empty()
            && self.modified.is_empty()
            && self.deleted.is_empty()
            && self.renamed.is_empty()
            && self.invalidated.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexReport {
    /// Graph generation after the run (unchanged for a no-op).
    pub generation: i64,
    pub extracted: Vec<String>,
    pub removed: Vec<String>,
    pub renamed: Vec<(String, String)>,
    pub unchanged: usize,
    /// Files whose extraction failed: they keep their previous data, stay
    /// stale and are retried on the next run.
    pub failed: Vec<(String, String)>,
}

/// One file's extraction outcome (a per-file error never fails the run).
pub type ExtractResult = Result<SourceBatch, String>;

impl Store {
    /// Current published graph generation.
    pub fn current_generation(&self) -> StoreResult<i64> {
        self.conn
            .query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
                r.get(0)
            })
            .map_err(StoreError::sqlite)
    }

    /// Record that `dependent_path`'s extraction depended on `inputs`
    /// (`(input_path, reason)`), replacing its previous dependencies.
    pub fn set_dependencies(
        &mut self,
        source_id: &str,
        dependent_path: &str,
        inputs: &[(String, String)],
    ) -> StoreResult<()> {
        crate::scoped::validate_scope(source_id, dependent_path)?;
        let _lock = self.writer_lock()?;
        self.atomic(|s| {
            s.conn
                .execute(
                    "DELETE FROM dependency WHERE source_id=?1 AND dependent_path=?2",
                    params![source_id, dependent_path],
                )
                .map_err(StoreError::sqlite)?;
            for (input, reason) in inputs {
                crate::scoped::validate_scope(source_id, input)?;
                s.conn
                    .execute(
                        "INSERT OR REPLACE INTO dependency (source_id, dependent_path, input_path, reason) \
                         VALUES (?1,?2,?3,?4)",
                        params![source_id, dependent_path, input, reason],
                    )
                    .map_err(StoreError::sqlite)?;
            }
            Ok(())
        })
    }

    /// Stat hints of every manifest row that has one (read-only).
    pub fn stat_hints(&self, source_id: &str) -> StoreResult<BTreeMap<String, StatHint>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT relative_path, content_hash, extractor_fingerprint, size, mtime_ns, scanned_at_ns \
                 FROM manifest WHERE source_id=?1 AND size IS NOT NULL AND mtime_ns IS NOT NULL \
                 AND scanned_at_ns IS NOT NULL",
            )
            .map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![source_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    StatHint {
                        content_hash: r.get(1)?,
                        fingerprint: r.get(2)?,
                        stat: FileStat {
                            size: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(u64::MAX),
                            mtime_ns: r.get(4)?,
                            scanned_at_ns: r.get(5)?,
                        },
                    },
                ))
            })
            .map_err(StoreError::sqlite)?;
        rows.collect::<Result<_, _>>().map_err(StoreError::sqlite)
    }

    /// Persisted semantic-adapter cache lookup (key includes all policy inputs).
    pub fn cache_get(&self, key: &str) -> StoreResult<Option<String>> {
        match self.conn.query_row(
            "SELECT payload FROM semantic_cache WHERE cache_key=?1",
            params![key],
            |r| r.get(0),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StoreError::sqlite(e)),
        }
    }

    /// Newest persisted cache entries (state records excluded), bounded.
    pub fn cache_load(&self, limit: usize) -> StoreResult<Vec<(String, String)>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT cache_key, payload FROM semantic_cache WHERE cache_key NOT LIKE 'state::%' \
                 ORDER BY created_generation DESC, cache_key LIMIT ?1",
            )
            .map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(StoreError::sqlite)?;
        rows.collect::<Result<_, _>>().map_err(StoreError::sqlite)
    }

    pub fn cache_put(&mut self, key: &str, payload: &str) -> StoreResult<()> {
        let _lock = self.writer_lock()?;
        let generation = self.current_generation()?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO semantic_cache (cache_key, payload, created_generation) \
                 VALUES (?1,?2,?3)",
                params![key, payload, generation],
            )
            .map_err(StoreError::sqlite)?;
        Ok(())
    }

    fn manifest_of(&self, source_id: &str) -> StoreResult<BTreeMap<String, (String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT relative_path, content_hash, extractor_fingerprint FROM manifest WHERE source_id=?1")
            .map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![source_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                ))
            })
            .map_err(StoreError::sqlite)?;
        let mut out = BTreeMap::new();
        for r in rows {
            let (p, v) = r.map_err(StoreError::sqlite)?;
            out.insert(p, v);
        }
        Ok(out)
    }

    fn strings(&self, sql: &str, args: &[&str]) -> StoreResult<Vec<String>> {
        let mut st = self.conn.prepare(sql).map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                r.get::<_, String>(0)
            })
            .map_err(StoreError::sqlite)?;
        rows.collect::<Result<_, _>>().map_err(StoreError::sqlite)
    }

    /// Classify `scanned` against the manifest. Read-only.
    pub fn plan_delta(
        &self,
        source_id: &str,
        scanned: &[ScannedFile],
        fingerprint: &str,
    ) -> StoreResult<Delta> {
        // Fail closed on a malformed source id even when nothing was scanned.
        crate::scoped::validate_scope(source_id, "x")?;
        let mut now: BTreeMap<&str, &str> = BTreeMap::new();
        for f in scanned {
            crate::scoped::validate_scope(source_id, &f.relative_path)?;
            now.insert(&f.relative_path, &f.content_hash);
        }
        let manifest = self.manifest_of(source_id)?;
        let mut added = Vec::new();
        let mut modified = Vec::new();
        let mut unchanged = BTreeSet::new();
        for (path, hash) in &now {
            match manifest.get(*path) {
                None => added.push(path.to_string()),
                Some((h, fp)) if h != hash || fp != fingerprint => modified.push(path.to_string()),
                Some(_) => {
                    unchanged.insert(path.to_string());
                }
            }
        }
        let mut deleted: Vec<String> = manifest
            .keys()
            .filter(|p| !now.contains_key(p.as_str()))
            .cloned()
            .collect();
        // Rename = exactly one deleted and one added file sharing a content hash.
        let mut renamed = Vec::new();
        let mut by_hash_added: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
        for a in &added {
            by_hash_added.entry(now[a.as_str()]).or_default().push(a);
        }
        let mut by_hash_deleted: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
        for d in &deleted {
            by_hash_deleted
                .entry(manifest[d].0.as_str())
                .or_default()
                .push(d);
        }
        for (hash, adds) in &by_hash_added {
            if let (1, Some(dels)) = (adds.len(), by_hash_deleted.get(hash)) {
                if dels.len() == 1 {
                    renamed.push((dels[0].clone(), adds[0].clone()));
                }
            }
        }
        renamed.sort();
        let rn_from: BTreeSet<&String> = renamed.iter().map(|r| &r.0).collect();
        let rn_to: BTreeSet<&String> = renamed.iter().map(|r| &r.1).collect();
        deleted.retain(|d| !rn_from.contains(d));
        added.retain(|a| !rn_to.contains(a));
        // Invalidation: dependents of any changed input, plus earlier failures.
        let mut changed_inputs: BTreeSet<&str> = BTreeSet::new();
        for p in added.iter().chain(&modified).chain(&deleted) {
            changed_inputs.insert(p);
        }
        for (f, t) in &renamed {
            changed_inputs.insert(f);
            changed_inputs.insert(t);
        }
        let mut invalidated = BTreeSet::new();
        for input in changed_inputs {
            for dep in self.strings(
                "SELECT dependent_path FROM dependency WHERE source_id=?1 AND input_path=?2",
                &[source_id, input],
            )? {
                if unchanged.contains(&dep) {
                    invalidated.insert(dep);
                }
            }
        }
        for dep in self.strings(
            "SELECT relative_path FROM dirty_journal WHERE source_id=?1",
            &[source_id],
        )? {
            if unchanged.contains(&dep) {
                invalidated.insert(dep);
            }
        }
        for p in &invalidated {
            unchanged.remove(p);
        }
        Ok(Delta {
            added,
            modified,
            deleted,
            renamed,
            unchanged: unchanged.into_iter().collect(),
            invalidated: invalidated.into_iter().collect(),
        })
    }

    /// Bring one source up to date with `scanned`, calling `extract` only for
    /// files that need it (serially, in path order). See
    /// [`Self::index_incremental_with`].
    pub fn index_incremental(
        &mut self,
        source_id: &str,
        scanned: &[ScannedFile],
        fingerprint: &str,
        extract: &mut dyn FnMut(&str) -> Result<SourceBatch, String>,
    ) -> StoreResult<IndexReport> {
        self.index_incremental_with(source_id, scanned, fingerprint, &mut |paths| {
            paths.iter().map(|p| extract(p)).collect()
        })
    }

    /// Like [`Self::index_incremental`] but extraction of the whole change set
    /// is delegated to `extract_all`, which receives the sorted paths and must
    /// return one result per path **in the same order** (it may run them in
    /// parallel).
    ///
    /// Locking: the per-source lock is held for the whole run (two runs of one
    /// source would race), but the workspace writer lock only covers the short
    /// apply transaction. Extraction, the slow part, therefore never blocks
    /// other sources or other processes, and a no-change run takes no writer
    /// lock at all. A failing extraction keeps that file's previous data
    /// (stale) and records it in the dirty journal; results are applied
    /// all-or-nothing and the generation is published once.
    pub fn index_incremental_with(
        &mut self,
        source_id: &str,
        scanned: &[ScannedFile],
        fingerprint: &str,
        extract_all: &mut dyn FnMut(&[String]) -> Vec<ExtractResult>,
    ) -> StoreResult<IndexReport> {
        let _source = crate::scoped::SourceLock::acquire(&self.path, source_id)?;
        let delta = self.plan_delta(source_id, scanned, fingerprint)?;
        if delta.is_noop() {
            return Ok(IndexReport {
                generation: self.current_generation()?,
                unchanged: delta.unchanged.len(),
                ..Default::default()
            });
        }
        let hash_of: BTreeMap<&str, &str> = scanned
            .iter()
            .map(|f| (f.relative_path.as_str(), f.content_hash.as_str()))
            .collect();
        let stat_of: BTreeMap<&str, FileStat> = scanned
            .iter()
            .filter_map(|f| f.stat.map(|t| (f.relative_path.as_str(), t)))
            .collect();
        let mut to_extract: BTreeSet<&String> = BTreeSet::new();
        to_extract.extend(delta.added.iter());
        to_extract.extend(delta.modified.iter());
        to_extract.extend(delta.renamed.iter().map(|r| &r.1));
        to_extract.extend(delta.invalidated.iter());
        // Phase 1: extract outside any lock and any write transaction.
        let paths: Vec<String> = to_extract.into_iter().cloned().collect();
        let mut outputs = extract_all(&paths);
        if outputs.len() != paths.len() {
            outputs.resize_with(paths.len(), || Err("extractor returned no result".into()));
        }
        let results: Vec<(String, Result<SourceBatch, String>)> = paths
            .into_iter()
            .zip(outputs)
            .map(|(path, r)| {
                let r = r.and_then(|b| {
                    if b.source_id == source_id && b.relative_path == path {
                        Ok(b)
                    } else {
                        Err("extractor returned a batch for a different source/path".to_string())
                    }
                });
                (path, r)
            })
            .collect();
        // Phase 2: take turns with other writers; the generation is read under
        // the lock so concurrent commits each publish a distinct one.
        let _lock = self.writer_lock()?;
        let generation = self.current_generation()?;
        let removed: Vec<String> = delta
            .deleted
            .iter()
            .cloned()
            .chain(delta.renamed.iter().map(|r| r.0.clone()))
            .collect();
        let any_ok = results.iter().any(|(_, r)| r.is_ok());
        let new_gen = if any_ok || !removed.is_empty() {
            generation + 1
        } else {
            generation
        };
        // Phase 2: apply atomically.
        let (extracted, failed) = self.atomic(|s| {
            for p in &removed {
                s.remove_source_file_unlocked(source_id, p)?;
                for sql in [
                    "DELETE FROM manifest WHERE source_id=?1 AND relative_path=?2",
                    "DELETE FROM dependency WHERE source_id=?1 AND dependent_path=?2",
                    "DELETE FROM dirty_journal WHERE source_id=?1 AND relative_path=?2",
                ] {
                    s.conn.execute(sql, params![source_id, p]).map_err(StoreError::sqlite)?;
                }
            }
            let mut extracted = Vec::new();
            let mut failed = Vec::new();
            for (path, res) in &results {
                match res {
                    Ok(batch) => {
                        s.apply_source_batch_unlocked(batch)?;
                        s.conn
                            .execute(
                                "INSERT OR REPLACE INTO manifest \
                                 (source_id, relative_path, content_hash, extractor_fingerprint, generation, \
                                  size, mtime_ns, scanned_at_ns) \
                                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                                params![
                                    source_id,
                                    path,
                                    hash_of[path.as_str()],
                                    fingerprint,
                                    new_gen,
                                    stat_of.get(path.as_str()).map(|t| i64::try_from(t.size).unwrap_or(i64::MAX)),
                                    stat_of.get(path.as_str()).map(|t| t.mtime_ns),
                                    stat_of.get(path.as_str()).map(|t| t.scanned_at_ns),
                                ],
                            )
                            .map_err(StoreError::sqlite)?;
                        s.conn
                            .execute(
                                "DELETE FROM dirty_journal WHERE source_id=?1 AND relative_path=?2",
                                params![source_id, path],
                            )
                            .map_err(StoreError::sqlite)?;
                        extracted.push(path.clone());
                    }
                    Err(msg) => {
                        let reason: String = msg.chars().take(500).collect();
                        s.conn
                            .execute(
                                "INSERT OR REPLACE INTO dirty_journal (source_id, relative_path, reason) \
                                 VALUES (?1,?2,?3)",
                                params![source_id, path, reason],
                            )
                            .map_err(StoreError::sqlite)?;
                        failed.push((path.clone(), msg.clone()));
                    }
                }
            }
            if new_gen != generation {
                s.conn
                    .execute("UPDATE graph_state SET generation=?1 WHERE id=1", params![new_gen])
                    .map_err(StoreError::sqlite)?;
            }
            Ok((extracted, failed))
        })?;
        Ok(IndexReport {
            generation: new_gen,
            extracted,
            removed,
            renamed: delta.renamed,
            unchanged: delta.unchanged.len(),
            failed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FulltextRow;
    use graphity_core::{ArtifactId, EdgeAssertion, EdgeKind, EdgeSource, Node, NodeKind};
    use std::collections::HashMap;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const FP: &str = "fp-v1";

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(dir.path().join("g.sqlite")).unwrap();
        s.migrate().unwrap();
        (dir, s)
    }

    /// "Files" for the fake extractor: path -> content. Hash = "h:" + content.
    type Files = BTreeMap<String, String>;

    fn files(list: &[(&str, &str)]) -> Files {
        list.iter()
            .map(|(p, c)| (p.to_string(), c.to_string()))
            .collect()
    }

    fn scan(f: &Files) -> Vec<ScannedFile> {
        f.iter()
            .map(|(p, c)| ScannedFile::new(p.clone(), format!("h:{c}")))
            .collect()
    }

    /// Deterministic fake extractor: a file node plus one node per word, and an
    /// FTS row with the content.
    fn extract_from(f: &Files, path: &str) -> Result<SourceBatch, String> {
        let content = f.get(path).ok_or_else(|| "missing".to_string())?;
        if content.contains("BROKEN") {
            return Err("parse error".into());
        }
        let file = ArtifactId::new(format!("file::{path}"));
        let mut nodes = vec![Node::new(file.clone(), NodeKind::File)];
        let mut edges = vec![];
        for w in content.split_whitespace() {
            let id = ArtifactId::new(format!("sym::{path}::{w}"));
            nodes.push(Node::new(id.clone(), NodeKind::File));
            edges.push(EdgeAssertion::declared(
                file.clone(),
                id,
                EdgeKind::Contains,
                EdgeSource::LanguageAdapter,
            ));
        }
        Ok(SourceBatch {
            source_id: A.into(),
            relative_path: path.into(),
            nodes,
            edges,
            evidence: vec![],
            fulltext: vec![FulltextRow {
                node_id: format!("file::{path}"),
                body: content.clone(),
            }],
            claims: vec![],
        })
    }

    fn run(s: &mut Store, f: &Files, calls: &mut Vec<String>) -> IndexReport {
        let scanned = scan(f);
        s.index_incremental(A, &scanned, FP, &mut |p| {
            calls.push(p.to_string());
            extract_from(f, p)
        })
        .unwrap()
    }

    /// Normalised graph state (excludes generation) for equivalence checks.
    fn snapshot(s: &Store) -> Vec<String> {
        let c = s.connection();
        let mut out = Vec::new();
        for (sql, tag) in [
            ("SELECT id||'|'||kind FROM nodes", "node"),
            ("SELECT id||'|'||from_id||'|'||to_id FROM edge_assertions", "edge"),
            ("SELECT node_id||'|'||body FROM node_fts", "fts"),
            (
                "SELECT source_id||'|'||relative_path||'|'||content_hash||'|'||extractor_fingerprint FROM manifest",
                "manifest",
            ),
            ("SELECT source_id||'|'||relative_path||'|'||target_kind||'|'||target_id FROM contribution", "contrib"),
        ] {
            let mut st = c.prepare(sql).unwrap();
            let rows = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
            for r in rows {
                out.push(format!("{tag}:{}", r.unwrap()));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn initial_build_extracts_everything_and_publishes_one_generation() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha beta"), ("b.md", "gamma")]);
        let mut calls = vec![];
        let rep = run(&mut s, &f, &mut calls);
        assert_eq!(calls, vec!["a.md", "b.md"]);
        assert_eq!(rep.generation, 1);
        assert_eq!(s.current_generation().unwrap(), 1);
        assert_eq!(rep.extracted.len(), 2);
    }

    #[test]
    fn no_change_update_calls_no_extractor_and_keeps_the_generation() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha"), ("b.md", "gamma")]);
        run(&mut s, &f, &mut vec![]);
        let before = snapshot(&s);
        let mut calls = vec![];
        let rep = run(&mut s, &f, &mut calls);
        assert!(
            calls.is_empty(),
            "no-op must not call extractors: {calls:?}"
        );
        assert_eq!(rep.generation, 1, "generation must not move on a no-op");
        assert_eq!(rep.unchanged, 2);
        assert_eq!(snapshot(&s), before);
    }

    #[test]
    fn add_modify_delete_rename_equal_a_clean_rebuild() {
        let (_d, mut inc) = store();
        let v1 = files(&[
            ("a.md", "alpha beta"),
            ("b.md", "gamma"),
            ("c.md", "delta"),
            ("old.md", "same content"),
        ]);
        run(&mut inc, &v1, &mut vec![]);
        // modify b, delete c, add d, rename old.md -> new.md (identical content)
        let v2 = files(&[
            ("a.md", "alpha beta"),
            ("b.md", "gamma changed"),
            ("d.md", "epsilon"),
            ("new.md", "same content"),
        ]);
        let mut calls = vec![];
        let rep = run(&mut inc, &v2, &mut calls);
        assert_eq!(calls, vec!["b.md", "d.md", "new.md"], "a.md untouched");
        assert_eq!(
            rep.renamed,
            vec![("old.md".to_string(), "new.md".to_string())]
        );
        assert!(rep.removed.contains(&"c.md".to_string()));
        assert_eq!(rep.generation, 2);

        let (_d2, mut clean) = store();
        run(&mut clean, &v2, &mut vec![]);
        assert_eq!(
            snapshot(&inc),
            snapshot(&clean),
            "incremental must equal clean rebuild"
        );
    }

    #[test]
    fn an_extractor_fingerprint_change_re_extracts_every_file() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha"), ("b.md", "beta")]);
        run(&mut s, &f, &mut vec![]);
        let mut calls = vec![];
        let scanned = scan(&f);
        s.index_incremental(A, &scanned, "fp-v2", &mut |p| {
            calls.push(p.to_string());
            extract_from(&f, p)
        })
        .unwrap();
        assert_eq!(calls, vec!["a.md", "b.md"]);
    }

    #[test]
    fn ambiguous_identical_content_is_not_treated_as_a_rename() {
        let (_d, mut s) = store();
        run(
            &mut s,
            &files(&[("x.md", "same"), ("y.md", "same")]),
            &mut vec![],
        );
        let f2 = files(&[("p.md", "same"), ("q.md", "same")]);
        let delta = s.plan_delta(A, &scan(&f2), FP).unwrap();
        assert!(delta.renamed.is_empty(), "{delta:?}");
        assert_eq!(delta.added, vec!["p.md", "q.md"]);
        assert_eq!(delta.deleted, vec!["x.md", "y.md"]);
    }

    #[test]
    fn dependents_of_a_changed_input_are_invalidated_and_re_extracted() {
        let (_d, mut s) = store();
        let f = files(&[("lib.md", "one"), ("user.md", "uses lib")]);
        run(&mut s, &f, &mut vec![]);
        s.set_dependencies(A, "user.md", &[("lib.md".into(), "imports".into())])
            .unwrap();
        let f2 = files(&[("lib.md", "one two"), ("user.md", "uses lib")]);
        let mut calls = vec![];
        let rep = run(&mut s, &f2, &mut calls);
        assert_eq!(calls, vec!["lib.md", "user.md"]);
        assert_eq!(rep.unchanged, 0);
        // deleting the input also invalidates the dependent
        let f3 = files(&[("user.md", "uses lib")]);
        let mut calls = vec![];
        run(&mut s, &f3, &mut calls);
        assert_eq!(calls, vec!["user.md"]);
    }

    #[test]
    fn a_failed_extraction_stays_stale_keeps_old_data_and_is_retried() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha"), ("b.md", "beta")]);
        run(&mut s, &f, &mut vec![]);
        let f2 = files(&[("a.md", "alpha BROKEN"), ("b.md", "beta two")]);
        let mut calls = vec![];
        let rep = run(&mut s, &f2, &mut calls);
        assert_eq!(rep.failed.len(), 1);
        assert_eq!(rep.failed[0].0, "a.md");
        // a.md keeps its previous data and old manifest hash; b.md advanced
        let ids: Vec<String> = s
            .list_all_nodes()
            .unwrap()
            .into_iter()
            .map(|n| n.id.to_string())
            .collect();
        assert!(
            ids.iter().any(|i| i.ends_with("sym::a.md::alpha")),
            "{ids:?}"
        );
        assert!(ids.iter().any(|i| i.ends_with("sym::b.md::two")));
        let dirty: i64 = s
            .connection()
            .query_row("SELECT COUNT(*) FROM dirty_journal", [], |r| r.get(0))
            .unwrap();
        assert_eq!(dirty, 1);
        // fixing the file clears the journal and equals a clean rebuild
        let f3 = files(&[("a.md", "alpha fixed"), ("b.md", "beta two")]);
        run(&mut s, &f3, &mut vec![]);
        let dirty: i64 = s
            .connection()
            .query_row("SELECT COUNT(*) FROM dirty_journal", [], |r| r.get(0))
            .unwrap();
        assert_eq!(dirty, 0);
        let (_d2, mut clean) = store();
        run(&mut clean, &f3, &mut vec![]);
        assert_eq!(snapshot(&s), snapshot(&clean));
    }

    #[test]
    fn a_dirty_file_is_retried_even_when_its_content_did_not_change() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha BROKEN")]);
        let rep = run(&mut s, &f, &mut vec![]);
        assert_eq!(rep.failed.len(), 1);
        let mut calls = vec![];
        run(&mut s, &f, &mut calls);
        assert_eq!(calls, vec!["a.md"], "dirty files are retried");
    }

    #[test]
    fn fts_rows_follow_the_delta_without_a_full_rebuild() {
        let (_d, mut s) = store();
        run(
            &mut s,
            &files(&[("a.md", "alpha"), ("b.md", "beta")]),
            &mut vec![],
        );
        run(
            &mut s,
            &files(&[("a.md", "alpha"), ("b.md", "beta gamma")]),
            &mut vec![],
        );
        let hits = s.fulltext_match("\"gamma\"", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].node_id, format!("{A}::file::b.md"));
        run(&mut s, &files(&[("a.md", "alpha")]), &mut vec![]);
        assert!(
            s.fulltext_match("\"beta\"", 10).unwrap().is_empty(),
            "deleted file leaves no FTS ghost"
        );
        assert_eq!(s.fulltext_match("\"alpha\"", 10).unwrap().len(), 1);
    }

    #[test]
    fn two_sources_with_the_same_paths_do_not_interfere() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha")]);
        run(&mut s, &f, &mut vec![]);
        // source B has the same relative path with different content
        let mut fb = SourceBatchFor::new(B);
        let scanned = vec![ScannedFile::new("a.md", "h:other")];
        s.index_incremental(B, &scanned, FP, &mut |p| Ok(fb.batch(p, "other")))
            .unwrap();
        // re-running A is still a no-op, and B's delete leaves A intact
        let mut calls = vec![];
        run(&mut s, &f, &mut calls);
        assert!(calls.is_empty());
        s.index_incremental(B, &[], FP, &mut |_| Err("unused".into()))
            .unwrap();
        let ids: Vec<String> = s
            .list_all_nodes()
            .unwrap()
            .into_iter()
            .map(|n| n.id.to_string())
            .collect();
        assert!(ids.iter().all(|i| i.starts_with(A)), "{ids:?}");
    }

    struct SourceBatchFor(&'static str, HashMap<String, String>);
    impl SourceBatchFor {
        fn new(src: &'static str) -> Self {
            Self(src, HashMap::new())
        }
        fn batch(&mut self, path: &str, content: &str) -> SourceBatch {
            self.1.insert(path.into(), content.into());
            SourceBatch {
                source_id: self.0.into(),
                relative_path: path.into(),
                nodes: vec![Node::new(
                    ArtifactId::new(format!("file::{path}")),
                    NodeKind::File,
                )],
                ..Default::default()
            }
        }
    }

    #[test]
    fn writers_are_excluded_by_the_workspace_lock() {
        let (dir, mut s) = store();
        let f = files(&[("a.md", "alpha")]);
        s.set_writer_wait(std::time::Duration::from_millis(100));
        let held = crate::scoped::WriterLock::try_acquire(&dir.path().join("g.sqlite")).unwrap();
        let scanned = scan(&f);
        let err = s
            .index_incremental(A, &scanned, FP, &mut |p| extract_from(&f, p))
            .unwrap_err();
        assert!(matches!(err, StoreError::WriterBusy(_)), "{err:?}");
        assert!(matches!(
            s.apply_source_batch(&extract_from(&f, "a.md").unwrap()),
            Err(StoreError::WriterBusy(_))
        ));
        assert!(matches!(s.remove_source(A), Err(StoreError::WriterBusy(_))));
        assert!(matches!(
            s.cache_put("k", "v"),
            Err(StoreError::WriterBusy(_))
        ));
        assert_eq!(s.current_generation().unwrap(), 0, "nothing was published");
        drop(held);
        s.index_incremental(A, &scanned, FP, &mut |p| extract_from(&f, p))
            .unwrap();
        assert_eq!(s.current_generation().unwrap(), 1);
    }

    #[test]
    fn stat_fingerprint_is_persisted_and_returned_as_hint() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha"), ("b.md", "beta")]);
        let mut scanned = scan(&f);
        scanned[0].stat = Some(FileStat {
            size: 5,
            mtime_ns: 111,
            scanned_at_ns: 999,
        });
        s.index_incremental(A, &scanned, FP, &mut |p| extract_from(&f, p))
            .unwrap();
        let hints = s.stat_hints(A).unwrap();
        assert_eq!(hints.len(), 1, "files without stat have no hint");
        let h = &hints["a.md"];
        assert_eq!(
            (h.stat.size, h.stat.mtime_ns, h.stat.scanned_at_ns),
            (5, 111, 999)
        );
        assert_eq!(h.content_hash, "h:alpha");
        assert_eq!(h.fingerprint, FP);
        assert!(s.stat_hints(B).unwrap().is_empty());
    }

    #[test]
    fn semantic_cache_roundtrips_and_survives_reopen() {
        let (dir, mut s) = store();
        assert_eq!(s.cache_get("k").unwrap(), None);
        s.cache_put("k", "{\"v\":1}").unwrap();
        s.cache_put("k", "{\"v\":2}").unwrap();
        drop(s);
        let mut s = Store::open(dir.path().join("g.sqlite")).unwrap();
        s.migrate().unwrap();
        assert_eq!(s.cache_get("k").unwrap().as_deref(), Some("{\"v\":2}"));
    }

    fn count(s: &Store, table: &str) -> i64 {
        s.connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn removing_a_source_clears_its_manifest_and_publishes_a_generation() {
        let (_d, mut s) = store();
        let f = files(&[("a.md", "alpha")]);
        s.index_incremental(A, &scan(&f), FP, &mut |p| extract_from(&f, p))
            .unwrap();
        let g = s.current_generation().unwrap();
        s.remove_source(A).unwrap();
        assert_eq!(
            count(&s, "manifest"),
            0,
            "manifest rows must not outlive the source"
        );
        assert_eq!(count(&s, "nodes"), 0);
        assert_eq!(
            s.current_generation().unwrap(),
            g + 1,
            "removal is a published change"
        );
        // re-registering the same source id re-populates (not seen as unchanged)
        let mut calls = vec![];
        let r = run(&mut s, &f, &mut calls);
        assert_eq!(r.extracted, ["a.md"]);
        assert!(count(&s, "nodes") > 0);
        // same for a single deleted file removed through the public API
        let g = s.current_generation().unwrap();
        s.remove_source_file(A, "a.md").unwrap();
        assert_eq!(count(&s, "manifest"), 0);
        assert_eq!(s.current_generation().unwrap(), g + 1);
    }

    #[test]
    fn extraction_of_different_sources_overlaps_and_only_commits_serialise() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("g.sqlite");
        {
            let mut s = Store::open(&db).unwrap();
            s.migrate().unwrap();
        }
        // Both extractors must be inside phase 1 at the same time: if the
        // writer lock covered extraction the barrier would never release.
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = [A, B]
            .into_iter()
            .map(|sid| {
                let (db, barrier) = (db.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let mut s = Store::open(&db).unwrap();
                    let f = files(&[("a.md", "alpha")]);
                    let scanned = scan(&f);
                    s.index_incremental(sid, &scanned, FP, &mut |p| {
                        barrier.wait();
                        let mut b = extract_from(&f, p)?;
                        b.source_id = sid.to_string();
                        Ok(b)
                    })
                })
            })
            .collect();
        for h in handles {
            let rep = h.join().unwrap().unwrap();
            assert_eq!(rep.extracted, vec!["a.md".to_string()]);
        }
        let s = Store::open(&db).unwrap();
        assert_eq!(
            s.current_generation().unwrap(),
            2,
            "one generation per commit"
        );
    }

    #[test]
    fn a_writer_queues_for_the_lock_instead_of_failing() {
        let (dir, mut s) = store();
        let f = files(&[("a.md", "alpha")]);
        let scanned = scan(&f);
        let db = dir.path().join("g.sqlite");
        let held = crate::scoped::WriterLock::try_acquire(&db).unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        s.set_writer_wait(std::time::Duration::from_secs(10));
        s.index_incremental(A, &scanned, FP, &mut |p| extract_from(&f, p))
            .unwrap();
        releaser.join().unwrap();
        assert_eq!(s.current_generation().unwrap(), 1);
    }

    #[test]
    fn the_same_source_cannot_be_indexed_twice_at_once() {
        let (dir, mut s) = store();
        let f = files(&[("a.md", "alpha")]);
        let scanned = scan(&f);
        let _running = crate::scoped::SourceLock::acquire(&dir.path().join("g.sqlite"), A).unwrap();
        let err = s
            .index_incremental(A, &scanned, FP, &mut |p| extract_from(&f, p))
            .unwrap_err();
        assert!(matches!(err, StoreError::SourceBusy(_)), "{err:?}");
        assert!(err.is_retryable());
    }
}
