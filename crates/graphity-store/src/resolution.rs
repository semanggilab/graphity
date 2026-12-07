//! Persistence for relationship resolution (T1.09). The resolver computes
//! links and reference states; this module only stores them atomically under
//! the workspace writer lock. Resolver edges carry `indexer = 'resolver'` and
//! are replaced wholesale on every run, so a stale link can never outlive the
//! mention or target that justified it.

use groundgraph_core::EdgeAssertion;
use rusqlite::params;
use std::collections::BTreeSet;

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
    /// None means the whole workspace; Some limits mutation to both endpoints.
    pub allowed_sources: Option<BTreeSet<String>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolutionCandidate {
    id: String,
    source_id: String,
    #[serde(rename = "label")]
    _label: String,
    #[serde(rename = "path")]
    _path: String,
}

fn id_in_scope(id: &str, allowed: Option<&BTreeSet<String>>) -> bool {
    let Some((source, local)) = id.split_once("::") else {
        return false;
    };
    !source.is_empty() && !local.is_empty() && allowed.is_none_or(|set| set.contains(source))
}

fn validate_resolution(res: &Resolution) -> StoreResult<()> {
    if res.edges.len() > 50_000 || res.refs.len() > 50_000 || res.claims.len() > 50_000 {
        return Err(StoreError::InvalidScope(
            "resolver batch exceeds its limit".into(),
        ));
    }
    let allowed = res.allowed_sources.as_ref();
    let mut edge_ids = BTreeSet::new();
    for edge in &res.edges {
        if !id_in_scope(edge.from_id.as_str(), allowed)
            || !id_in_scope(edge.to_id.as_str(), allowed)
            || edge.indexer.as_deref() != Some(RESOLVER_INDEXER)
            || edge.kind != groundgraph_core::EdgeKind::References
            || edge.status != groundgraph_core::EdgeStatus::Proposed
        {
            return Err(StoreError::InvalidScope(
                "resolver edge is outside scope or invalid".into(),
            ));
        }
        edge_ids.insert(edge.id.as_str());
    }
    for reference in &res.refs {
        if !id_in_scope(&reference.from_id, allowed)
            || reference
                .target_id
                .as_ref()
                .is_some_and(|id| !id_in_scope(id, allowed))
            || reference.candidates_json.len() > 65_536
        {
            return Err(StoreError::InvalidScope(
                "resolver reference is outside scope or invalid".into(),
            ));
        }
        let candidates: Vec<ResolutionCandidate> = serde_json::from_str(&reference.candidates_json)
            .map_err(|_| StoreError::InvalidScope("invalid resolver candidates".into()))?;
        for candidate in candidates {
            if !id_in_scope(&candidate.id, allowed)
                || candidate
                    .id
                    .split_once("::")
                    .is_none_or(|(source, _)| source != candidate.source_id)
            {
                return Err(StoreError::InvalidScope(
                    "resolver candidate is outside scope".into(),
                ));
            }
        }
    }
    for contribution in &res.claims {
        if !id_in_scope(&contribution.claim.subject_id, allowed)
            || contribution
                .claim
                .edge_id
                .as_deref()
                .is_none_or(|id| !edge_ids.contains(id))
            || !id_in_scope(&contribution.evidence.artifact_id, allowed)
            || contribution.evidence.extractor_version != "resolver-v1"
            || contribution
                .claim
                .subject_id
                .split_once("::")
                .is_none_or(|(source, _)| source != contribution.evidence.source_id)
        {
            return Err(StoreError::InvalidScope(
                "resolver claim is outside scope or invalid".into(),
            ));
        }
    }
    Ok(())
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
        validate_resolution(res)?;
        let _lock = WriterLock::try_acquire(&self.path)?;
        self.atomic(|s| {
            let actual = s.current_generation()?;
            if actual != generation {
                return Err(StoreError::ResolutionGenerationChanged {
                    expected: generation,
                    actual,
                });
            }
            for edge in &res.edges {
                let present: bool = s.conn.query_row("SELECT EXISTS(SELECT 1 FROM nodes WHERE id=?1) AND EXISTS(SELECT 1 FROM nodes WHERE id=?2)", params![edge.from_id.as_str(),edge.to_id.as_str()], |r| r.get(0)).map_err(StoreError::sqlite)?;
                if !present {
                    return Err(StoreError::InvalidScope("resolver edge endpoint is missing".into()));
                }
            }
            let allowed = res.allowed_sources.as_ref().map(serde_json::to_string).transpose().map_err(|_| StoreError::InvalidScope("cannot encode resolver source scope".into()))?;
            let old_evidence: Vec<String> = {
                let mut st = s.conn.prepare("SELECT DISTINCT e.id FROM evidence e JOIN claim_evidence ce ON ce.evidence_id=e.id JOIN graph_claim c ON c.id=ce.claim_id JOIN edge_assertions g ON g.id=c.edge_id WHERE g.indexer=?1 AND json_extract(e.metadata_json,'$.extractor_version')='resolver-v1' AND (?2 IS NULL OR (substr(g.from_id,1,instr(g.from_id,'::')-1) IN (SELECT value FROM json_each(?2)) AND substr(g.to_id,1,instr(g.to_id,'::')-1) IN (SELECT value FROM json_each(?2))))").map_err(StoreError::sqlite)?;
                let rows = st.query_map(params![RESOLVER_INDEXER,allowed], |r| r.get(0)).map_err(StoreError::sqlite)?;
                rows.collect::<Result<_,_>>().map_err(StoreError::sqlite)?
            };
            for id in &old_evidence {
                s.conn.execute("DELETE FROM claim_evidence WHERE evidence_id=?1 AND claim_id IN (SELECT c.id FROM graph_claim c JOIN edge_assertions g ON g.id=c.edge_id WHERE g.indexer=?2 AND (?3 IS NULL OR (substr(g.from_id,1,instr(g.from_id,'::')-1) IN (SELECT value FROM json_each(?3)) AND substr(g.to_id,1,instr(g.to_id,'::')-1) IN (SELECT value FROM json_each(?3)))))", params![id, RESOLVER_INDEXER,allowed]).map_err(StoreError::sqlite)?;
            }
            for id in old_evidence {
                s.conn.execute("DELETE FROM contribution WHERE target_kind='evidence' AND target_id=?1 AND NOT EXISTS(SELECT 1 FROM claim_evidence WHERE evidence_id=?1)", [&id]).map_err(StoreError::sqlite)?;
                s.conn.execute("DELETE FROM evidence WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM claim_evidence WHERE evidence_id=?1)", [&id]).map_err(StoreError::sqlite)?;
            }
            s.cleanup_unreferenced_claims()?;
            let edge_ids: Vec<&str> = res.edges.iter().map(|edge| edge.id.as_str()).collect();
            let new_ids = serde_json::to_string(&edge_ids).map_err(|_| StoreError::InvalidClaim("cannot encode resolver edge IDs".into()))?;
            s.conn.execute("DELETE FROM edge_assertions WHERE indexer=?1 AND status='proposed' AND (?3 IS NULL OR (substr(from_id,1,instr(from_id,'::')-1) IN (SELECT value FROM json_each(?3)) AND substr(to_id,1,instr(to_id,'::')-1) IN (SELECT value FROM json_each(?3)))) AND (NOT EXISTS(SELECT 1 FROM nodes WHERE id=edge_assertions.from_id) OR NOT EXISTS(SELECT 1 FROM nodes WHERE id=edge_assertions.to_id) OR (id NOT IN (SELECT value FROM json_each(?2)) AND NOT EXISTS(SELECT 1 FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id WHERE c.edge_id=edge_assertions.id)))", params![RESOLVER_INDEXER,new_ids,allowed]).map_err(StoreError::sqlite)?;
            s.conn
                .execute("DELETE FROM reference WHERE ?1 IS NULL OR (substr(from_id,1,instr(from_id,'::')-1) IN (SELECT value FROM json_each(?1)) AND (target_id IS NULL OR substr(target_id,1,instr(target_id,'::')-1) IN (SELECT value FROM json_each(?1))) AND NOT EXISTS(SELECT 1 FROM json_each(reference.candidates_json) candidate WHERE COALESCE(json_extract(candidate.value,'$.source_id'),'') NOT IN (SELECT value FROM json_each(?1))))", params![allowed])
                .map_err(StoreError::sqlite)?;
            for edge in &res.edges {
                s.conn.execute("INSERT INTO edge_assertions(id,from_id,to_id,kind,source,certainty,status,confidence,evidence_json,source_file,indexer,metadata_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(id) DO NOTHING", params![edge.id.as_str(),edge.from_id.as_str(),edge.to_id.as_str(),edge.kind.as_str(),edge.source.as_str(),edge.certainty.as_str(),edge.status.as_str(),f64::from(edge.confidence),edge.evidence_json,edge.source_file,edge.indexer,edge.metadata_json]).map_err(StoreError::sqlite)?;
                s.conn.execute("UPDATE edge_assertions SET certainty=?2,confidence=?3,evidence_json=?4,source_file=?5,metadata_json=?6 WHERE id=?1 AND indexer=?7 AND status='proposed' AND NOT (certainty='fact' AND ?2='candidate' AND EXISTS(SELECT 1 FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id WHERE c.edge_id=edge_assertions.id AND c.method IN ('explicit','deterministic')))", params![edge.id.as_str(),edge.certainty.as_str(),f64::from(edge.confidence),edge.evidence_json,edge.source_file,edge.metadata_json,RESOLVER_INDEXER]).map_err(StoreError::sqlite)?;
            }
            for contribution in &res.claims {
                s.record_claim_unlocked(&contribution.claim, &contribution.evidence, false)?;
            }
            for r in &res.refs {
                s.conn
                    .execute(
                        "INSERT INTO reference \
                         (from_id, mention, kind, state, method, target_id, candidates_json) \
                         VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(from_id,mention,kind) DO UPDATE SET state=excluded.state,method=excluded.method,target_id=excluded.target_id,candidates_json=excluded.candidates_json WHERE ?8 IS NULL OR ((reference.target_id IS NULL OR substr(reference.target_id,1,instr(reference.target_id,'::')-1) IN (SELECT value FROM json_each(?8))) AND NOT EXISTS(SELECT 1 FROM json_each(reference.candidates_json) candidate WHERE COALESCE(json_extract(candidate.value,'$.source_id'),'') NOT IN (SELECT value FROM json_each(?8))))",
                        params![
                            r.from_id,
                            r.mention,
                            r.kind,
                            r.state,
                            r.method,
                            r.target_id,
                            r.candidates_json,
                            allowed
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

    /// Read reference states without exposing targets or candidates outside the
    /// caller's authorized sources. A filtered result is explicitly unresolved.
    pub fn reference_rows_scoped(
        &self,
        state: Option<&str>,
        allowed: &BTreeSet<String>,
    ) -> StoreResult<Vec<RefRow>> {
        if allowed.len() > 1000 {
            return Err(StoreError::InvalidScope(
                "too many authorized sources".into(),
            ));
        }
        let scope = serde_json::to_string(allowed)
            .map_err(|_| StoreError::InvalidScope("cannot encode source scope".into()))?;
        let mut st = self.conn.prepare(
            "WITH allowed(id) AS (SELECT value FROM json_each(?2)), visible AS (\
             SELECT from_id,mention,kind,state,method,target_id,candidates_json,\
             CASE WHEN (target_id IS NOT NULL AND substr(target_id,1,instr(target_id,'::')-1) NOT IN (SELECT id FROM allowed)) OR EXISTS(SELECT 1 FROM json_each(reference.candidates_json) candidate WHERE COALESCE(json_extract(candidate.value,'$.source_id'),'') NOT IN (SELECT id FROM allowed)) THEN 1 ELSE 0 END AS hidden \
             FROM reference WHERE substr(from_id,1,instr(from_id,'::')-1) IN (SELECT id FROM allowed)), projected AS (\
             SELECT from_id,mention,kind,CASE WHEN hidden=1 THEN 'unresolved' ELSE state END AS state,CASE WHEN hidden=1 THEN 'scope_filtered' ELSE method END AS method,CASE WHEN hidden=1 THEN NULL ELSE target_id END AS target_id,CASE WHEN hidden=1 THEN '[]' ELSE candidates_json END AS candidates_json FROM visible) \
             SELECT from_id,mention,kind,state,method,target_id,candidates_json FROM projected WHERE (?1 IS NULL OR state=?1) ORDER BY from_id,mention,kind LIMIT 1001"
        ).map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![state, scope], |r| {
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
        let rows = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::sqlite)?;
        if rows.len() > 1000 {
            return Err(StoreError::ReconciliationLimitExceeded { limit: 1000 });
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod generation_tests {
    use super::*;
    use groundgraph_core::{ArtifactId, EdgeAssertion, EdgeKind, EdgeSource};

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

    #[test]
    fn restricted_resolution_rejects_an_edge_outside_its_scope() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("graph.sqlite")).unwrap();
        store.migrate().unwrap();
        let a = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let b = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let mut edge = EdgeAssertion::declared(
            ArtifactId::new(format!("{a}::from")),
            ArtifactId::new(format!("{b}::to")),
            EdgeKind::References,
            EdgeSource::Markdown,
        );
        edge.indexer = Some(RESOLVER_INDEXER.into());
        edge.status = groundgraph_core::EdgeStatus::Proposed;
        let result = Resolution {
            edges: vec![edge],
            allowed_sources: Some(BTreeSet::from([a.to_string()])),
            ..Default::default()
        };
        let generation = store.current_generation().unwrap();
        assert!(store
            .replace_resolution(&result, generation, "restricted")
            .is_err());
        let count: i64 = store
            .connection()
            .query_row("SELECT count(*) FROM edge_assertions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
