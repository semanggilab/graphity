//! Persistence for relationship resolution (T1.09). The resolver computes
//! links and reference states; this module only stores them atomically under
//! the workspace writer lock. Resolver edges carry `indexer = 'resolver'` and
//! are replaced wholesale on every run, so a stale link can never outlive the
//! mention or target that justified it.

use groundgraph_core::EdgeAssertion;
use rusqlite::params;

use crate::scoped::WriterLock;
use crate::{Store, StoreError, StoreResult};

/// Indexer tag of every edge written by the resolver.
pub const RESOLVER_INDEXER: &str = "resolver";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRow {
    pub from_id: String,
    pub mention: String,
    pub kind: String,
    /// `resolved` | `ambiguous` | `unresolved`
    pub state: String,
    pub method: String,
    pub target_id: Option<String>,
    pub candidates_json: String,
}

#[derive(Debug, Clone, Default)]
pub struct Resolution {
    pub edges: Vec<EdgeAssertion>,
    pub refs: Vec<RefRow>,
    /// Claims use workspace-qualified node/edge IDs; evidence IDs are local
    /// to their owning source and are namespaced by the store.
    pub claims: Vec<crate::reconciliation::ClaimContribution>,
}

impl Store {
    /// `(generation, scope)` of the last resolver run, if any.
    pub fn resolver_state(&self) -> StoreResult<Option<(i64, String)>> {
        match self.conn.query_row(
            "SELECT generation, scope FROM resolver_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StoreError::sqlite(e)),
        }
    }

    /// Replace every resolver edge and reference row in one transaction and
    /// record the generation/scope they were computed for.
    pub fn replace_resolution(
        &mut self,
        res: &Resolution,
        generation: i64,
        scope: &str,
    ) -> StoreResult<()> {
        let _lock = WriterLock::try_acquire(&self.path)?;
        self.atomic(|s| {
            let actual = s.current_generation()?;
            if actual != generation {
                return Err(StoreError::ResolutionGenerationChanged {
                    expected: generation,
                    actual,
                });
            }
            let old_evidence: Vec<String> = {
                let mut st = s.conn.prepare("SELECT DISTINCT e.id FROM evidence e JOIN claim_evidence ce ON ce.evidence_id=e.id JOIN graph_claim c ON c.id=ce.claim_id JOIN edge_assertions g ON g.id=c.edge_id WHERE g.indexer=?1 AND json_extract(e.metadata_json,'$.extractor_version')='resolver-v1'").map_err(StoreError::sqlite)?;
                let rows = st.query_map(params![RESOLVER_INDEXER], |r| r.get(0)).map_err(StoreError::sqlite)?;
                rows.collect::<Result<_,_>>().map_err(StoreError::sqlite)?
            };
            s.conn
                .execute(
                    "DELETE FROM edge_assertions WHERE indexer=?1",
                    params![RESOLVER_INDEXER],
                )
                .map_err(StoreError::sqlite)?;
            for id in old_evidence {
                s.conn.execute("DELETE FROM contribution WHERE target_kind='evidence' AND target_id=?1 AND NOT EXISTS(SELECT 1 FROM claim_evidence WHERE evidence_id=?1)", [&id]).map_err(StoreError::sqlite)?;
                s.conn.execute("DELETE FROM evidence WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM claim_evidence WHERE evidence_id=?1)", [&id]).map_err(StoreError::sqlite)?;
            }
            s.cleanup_unreferenced_claims()?;
            s.conn
                .execute("DELETE FROM reference", [])
                .map_err(StoreError::sqlite)?;
            s.upsert_edges_bulk(&res.edges)?;
            for contribution in &res.claims {
                s.record_claim_unlocked(&contribution.claim, &contribution.evidence, false)?;
            }
            for r in &res.refs {
                s.conn
                    .execute(
                        "INSERT OR REPLACE INTO reference \
                         (from_id, mention, kind, state, method, target_id, candidates_json) \
                         VALUES (?1,?2,?3,?4,?5,?6,?7)",
                        params![
                            r.from_id,
                            r.mention,
                            r.kind,
                            r.state,
                            r.method,
                            r.target_id,
                            r.candidates_json
                        ],
                    )
                    .map_err(StoreError::sqlite)?;
            }
            s.conn
                .execute(
                    "INSERT OR REPLACE INTO resolver_state (id, generation, scope) VALUES (1,?1,?2)",
                    params![generation, scope],
                )
                .map_err(StoreError::sqlite)?;
            Ok(())
        })
    }

    /// Reference rows, optionally filtered by state, ordered deterministically.
    pub fn reference_rows(&self, state: Option<&str>) -> StoreResult<Vec<RefRow>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT from_id, mention, kind, state, method, target_id, candidates_json \
                 FROM reference WHERE (?1 IS NULL OR state=?1) ORDER BY from_id, mention, kind",
            )
            .map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![state], |r| {
                Ok(RefRow {
                    from_id: r.get(0)?,
                    mention: r.get(1)?,
                    kind: r.get(2)?,
                    state: r.get(3)?,
                    method: r.get(4)?,
                    target_id: r.get(5)?,
                    candidates_json: r.get(6)?,
                })
            })
            .map_err(StoreError::sqlite)?;
        rows.collect::<Result<_, _>>().map_err(StoreError::sqlite)
    }
}

#[cfg(test)]
mod generation_tests {
    use super::*;

    #[test]
    fn stale_resolution_cannot_replace_a_newer_generation() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("graph.sqlite")).unwrap();
        store.migrate().unwrap();
        let generation = store.current_generation().unwrap();
        store
            .replace_resolution(&Resolution::default(), generation, "previous")
            .unwrap();
        store
            .remove_source("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
            .unwrap();
        assert!(store.current_generation().unwrap() > generation);
        let error = store
            .replace_resolution(&Resolution::default(), generation, "stale")
            .unwrap_err();
        assert!(error.is_retryable());
        assert_eq!(
            store.resolver_state().unwrap(),
            Some((generation, "previous".into()))
        );
    }
}
