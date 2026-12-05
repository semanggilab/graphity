//! Internal claim/evidence reconciliation within one workspace graph.
use groundgraph_core::artifact_id::{scoped_id, ArtifactId};
use groundgraph_core::EvidenceKind;
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

use crate::scoped::{validate_scope, WriterLock};
use crate::{Store, StoreError, StoreResult};

const MAX_RECONCILIATION_RESULTS: usize = 1000;
type StoredEvidenceIdentity = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimMethod {
    Deterministic,
    Explicit,
    Inferred,
}

impl ClaimMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Deterministic => "deterministic",
            Self::Explicit => "explicit",
            Self::Inferred => "inferred",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClaimInput {
    pub subject_id: String,
    pub edge_id: Option<String>,
    pub predicate: String,
    pub value_json: String,
    pub scope: String,
    pub unit: Option<String>,
    pub revision: Option<String>,
    pub method: ClaimMethod,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceInput {
    pub id: String,
    pub source_id: String,
    pub relative_path: String,
    pub artifact_id: String,
    pub revision: Option<String>,
    pub locator: String,
    pub content_hash: String,
    pub extractor_version: String,
    pub kind: EvidenceKind,
}

/// One source-local claim and its evidence, supplied by an extractor batch.
#[derive(Debug, Clone)]
pub struct ClaimContribution {
    pub claim: ClaimInput,
    pub evidence: EvidenceInput,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContradictionCandidate {
    pub left_claim_id: String,
    pub right_claim_id: String,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
    Confirmed,
    Rejected,
}

impl ReviewState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimReview {
    pub state: ReviewState,
    pub reviewer: String,
    pub reviewed_at: String,
}

fn valid_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn source_scope_json(allowed: &BTreeSet<String>) -> StoreResult<String> {
    if allowed.len() > MAX_RECONCILIATION_RESULTS {
        return Err(StoreError::InvalidScope(
            "too many authorized sources".into(),
        ));
    }
    serde_json::to_string(allowed)
        .map_err(|_| StoreError::InvalidScope("invalid source scope".into()))
}

fn claim_identity(claim: &ClaimInput, value: &str) -> StoreResult<String> {
    let mut hash = Sha256::new();
    for field in [
        Some(claim.subject_id.as_str()),
        claim.edge_id.as_deref(),
        Some(claim.predicate.as_str()),
        Some(value),
        Some(claim.scope.as_str()),
        claim.unit.as_deref(),
        claim.revision.as_deref(),
        Some(claim.method.as_str()),
    ] {
        match field {
            Some(value) => {
                hash.update([1]);
                let len = u64::try_from(value.len())
                    .map_err(|_| StoreError::InvalidClaim("identity field too long".into()))?;
                hash.update(len.to_be_bytes());
                hash.update(value.as_bytes());
            }
            None => hash.update([0]),
        }
    }
    Ok(format!("claim::{:x}", hash.finalize()))
}

impl Store {
    /// Record an explicit review. The caller is responsible for authorizing
    /// the reviewer; a model result must never invoke this as human review.
    pub fn review_claim(
        &mut self,
        claim: &ClaimInput,
        state: ReviewState,
        reviewer: &str,
    ) -> StoreResult<()> {
        if !valid_text(reviewer, 256) {
            return Err(StoreError::InvalidClaim("reviewer is required".into()));
        }
        let _lock = WriterLock::try_acquire(&self.path)?;
        self.atomic(|s| {
            let changed = s.conn.execute(
                "INSERT INTO claim_review(subject_id,edge_id,predicate,value_json,scope,unit,revision,method,state,reviewer) SELECT subject_id,edge_id,predicate,value_json,scope,unit,revision,method,?9,?10 FROM graph_claim WHERE subject_id=?1 AND edge_id IS ?2 AND predicate=?3 AND value_json=json(?4) AND scope=?5 AND unit IS ?6 AND revision IS ?7 AND method=?8",
                params![claim.subject_id,claim.edge_id,claim.predicate,claim.value_json,claim.scope,claim.unit,claim.revision,claim.method.as_str(),state.as_str(),reviewer],
            ).map_err(StoreError::sqlite)?;
            if changed != 1 {
                return Err(StoreError::InvalidClaim("review requires exactly one current claim".into()));
            }
            s.conn.execute("UPDATE graph_state SET generation=generation+1 WHERE id=1", []).map_err(StoreError::sqlite)?;
            Ok(())
        })
    }

    /// Read the latest explicit review, including when its derived claim has
    /// disappeared. A review is not evidence of current implementation or a
    /// successful test execution.
    pub fn review_for_claim_scoped(
        &self,
        claim: &ClaimInput,
        allowed: &BTreeSet<String>,
    ) -> StoreResult<Option<ClaimReview>> {
        let scope = source_scope_json(allowed)?;
        let scoped = ArtifactId::new(&claim.subject_id);
        let Some((source_id, _)) = groundgraph_core::artifact_id::split_scoped(&scoped) else {
            return Ok(None);
        };
        if !allowed.contains(source_id) {
            return Ok(None);
        }
        if let Some(edge_id) = &claim.edge_id {
            let visible: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM edge_assertions g JOIN nodes n1 ON n1.id=g.from_id JOIN nodes n2 ON n2.id=g.to_id WHERE g.id=?1 AND n1.source_id IN (SELECT value FROM json_each(?2)) AND n2.source_id IN (SELECT value FROM json_each(?2)))",
                params![edge_id, scope], |r| r.get(0),
            ).map_err(StoreError::sqlite)?;
            if !visible {
                return Ok(None);
            }
        }
        let row: Option<(String,String,String)> = self.conn.query_row(
            "SELECT state,reviewer,reviewed_at FROM claim_review WHERE subject_id=?1 AND edge_id IS ?2 AND predicate=?3 AND value_json=json(?4) AND scope=?5 AND unit IS ?6 AND revision IS ?7 AND method=?8 ORDER BY id DESC LIMIT 1",
            params![claim.subject_id,claim.edge_id,claim.predicate,claim.value_json,claim.scope,claim.unit,claim.revision,claim.method.as_str()],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional().map_err(StoreError::sqlite)?;
        row.map(|(state, reviewer, reviewed_at)| {
            let state = match state.as_str() {
                "confirmed" => ReviewState::Confirmed,
                "rejected" => ReviewState::Rejected,
                _ => {
                    return Err(StoreError::InvalidClaim(
                        "invalid stored review state".into(),
                    ))
                }
            };
            Ok(ClaimReview {
                state,
                reviewer,
                reviewed_at,
            })
        })
        .transpose()
    }
    /// Attach one grounded evidence item to a claim. Callers must authorize the
    /// workspace and source before invoking this internal storage interface.
    pub fn record_claim(
        &mut self,
        claim: &ClaimInput,
        evidence: &EvidenceInput,
    ) -> StoreResult<()> {
        if evidence.extractor_version == "resolver-v1" {
            return Err(StoreError::InvalidClaim(
                "resolver provenance is reserved".into(),
            ));
        }
        let _lock = WriterLock::try_acquire(&self.path)?;
        self.record_claim_unlocked(claim, evidence, true)
    }

    /// The caller holds the workspace writer lock. Batch callers publish their
    /// generation once for the whole transaction, not once per claim.
    pub(crate) fn record_claim_unlocked(
        &mut self,
        claim: &ClaimInput,
        evidence: &EvidenceInput,
        publish_generation: bool,
    ) -> StoreResult<()> {
        validate_scope(&evidence.source_id, &evidence.relative_path)?;
        if !valid_text(&claim.subject_id, 4096)
            || claim.edge_id.as_ref().is_some_and(|s| !valid_text(s, 4096))
            || !valid_text(&claim.predicate, 256)
            || !valid_text(&claim.scope, 1024)
            || claim.value_json.len() > 16_384
            || !valid_text(&evidence.id, 1024)
            || !valid_text(&evidence.locator, 1024)
            || evidence.content_hash.len() != 64
            || !evidence
                .content_hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !valid_text(&evidence.extractor_version, 256)
            || claim.unit.as_ref().is_some_and(|s| !valid_text(s, 256))
            || claim
                .revision
                .as_ref()
                .is_some_and(|s| !valid_text(s, 1024))
            || evidence.revision != claim.revision
        {
            return Err(StoreError::InvalidClaim(
                "invalid or inconsistent claim/evidence fields".into(),
            ));
        }
        self.atomic(|s| {
            let valid_json: bool = s.conn.query_row("SELECT json_valid(?1)", [&claim.value_json], |r| r.get(0)).map_err(StoreError::sqlite)?;
            if !valid_json {
                return Err(StoreError::InvalidClaim("claim value is not JSON".into()));
            }
            let artifact_ok: bool = s.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM nodes WHERE id=?1 AND source_id=?2 AND path=?3 AND content_hash=?4)",
                params![evidence.artifact_id, evidence.source_id, evidence.relative_path, evidence.content_hash], |r| r.get(0),
            ).map_err(StoreError::sqlite)?;
            let subject_ok: bool = s.conn.query_row("SELECT EXISTS(SELECT 1 FROM nodes WHERE id=?1)", [&claim.subject_id], |r| r.get(0)).map_err(StoreError::sqlite)?;
            let edge_ok: bool = match &claim.edge_id {
                Some(id) => s.conn.query_row("SELECT EXISTS(SELECT 1 FROM edge_assertions WHERE id=?1 AND from_id=?2)", params![id, claim.subject_id], |r| r.get(0)).map_err(StoreError::sqlite)?,
                None => true,
            };
            if !artifact_ok || !subject_ok || !edge_ok {
                return Err(StoreError::InvalidClaim("unknown or mismatched artifact, subject, or edge".into()));
            }
            let value: String = s.conn.query_row("SELECT json(?1)", [&claim.value_json], |r| r.get(0)).map_err(StoreError::sqlite)?;
            let metadata: String = s.conn.query_row("SELECT json_object('revision',?1,'locator',?2,'extractor_version',?3)", params![evidence.revision, evidence.locator, evidence.extractor_version], |r| r.get(0)).map_err(StoreError::sqlite)?;
            let evidence_id = scoped_id(&evidence.source_id, &ArtifactId::new(&evidence.id)).to_string();
            let existing: Option<StoredEvidenceIdentity> = s.conn.query_row(
                "SELECT artifact_id,kind,path,hash,metadata_json,source_id FROM evidence WHERE id=?1", [&evidence_id],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
            ).optional().map_err(StoreError::sqlite)?;
            if let Some(existing) = existing {
                if existing != (evidence.artifact_id.clone(), evidence.kind.as_str().to_string(), Some(evidence.relative_path.clone()), Some(evidence.content_hash.clone()), Some(metadata.clone()), Some(evidence.source_id.clone())) {
                    return Err(StoreError::InvalidClaim("evidence ID already identifies different provenance".into()));
                }
            } else {
                s.conn.execute("INSERT INTO evidence(id,artifact_id,kind,path,hash,metadata_json,source_id) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![evidence_id,evidence.artifact_id,evidence.kind.as_str(),evidence.relative_path,evidence.content_hash,metadata,evidence.source_id]).map_err(StoreError::sqlite)?;
            }
            let claim_id: Option<String> = s.conn.query_row(
                "SELECT id FROM graph_claim WHERE subject_id=?1 AND edge_id IS ?2 AND predicate=?3 AND value_json=?4 AND scope=?5 AND unit IS ?6 AND revision IS ?7 AND method=?8",
                params![claim.subject_id,claim.edge_id,claim.predicate,value,claim.scope,claim.unit,claim.revision,claim.method.as_str()], |r| r.get(0),
            ).optional().map_err(StoreError::sqlite)?;
            let claim_id = match claim_id {
                Some(id) => id,
                None => {
                    let id = claim_identity(claim, &value)?;
                    s.conn.execute("INSERT INTO graph_claim(id,subject_id,edge_id,predicate,value_json,scope,unit,revision,method) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)", params![id,claim.subject_id,claim.edge_id,claim.predicate,value,claim.scope,claim.unit,claim.revision,claim.method.as_str()]).map_err(StoreError::sqlite)?;
                    id
                }
            };
            let ownership = s.conn.execute("INSERT OR IGNORE INTO contribution(source_id,relative_path,target_kind,target_id) VALUES(?1,?2,'evidence',?3)", params![evidence.source_id,evidence.relative_path,evidence_id]).map_err(StoreError::sqlite)?;
            let support = s.conn.execute("INSERT OR IGNORE INTO claim_evidence(claim_id,evidence_id) VALUES(?1,?2)", params![claim_id,evidence_id]).map_err(StoreError::sqlite)?;
            if publish_generation && (ownership != 0 || support != 0) {
                s.conn.execute("UPDATE graph_state SET generation=generation+1 WHERE id=1", []).map_err(StoreError::sqlite)?;
            }
            Ok(())
        })
    }

    pub fn support_for_edge_scoped(
        &self,
        edge_id: &str,
        allowed: &BTreeSet<String>,
    ) -> StoreResult<Vec<EvidenceInput>> {
        let scope = source_scope_json(allowed)?;
        let mut st = self.conn.prepare("WITH allowed(id) AS (SELECT value FROM json_each(?2)) SELECT DISTINCT e.id,e.source_id,e.path,e.artifact_id,json_extract(e.metadata_json,'$.revision'),json_extract(e.metadata_json,'$.locator'),e.hash,json_extract(e.metadata_json,'$.extractor_version'),e.kind FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id JOIN evidence e ON e.id=ce.evidence_id JOIN edge_assertions g ON g.id=c.edge_id JOIN nodes n1 ON n1.id=g.from_id JOIN nodes n2 ON n2.id=g.to_id WHERE c.edge_id=?1 AND e.source_id IN (SELECT id FROM allowed) AND n1.source_id IN (SELECT id FROM allowed) AND n2.source_id IN (SELECT id FROM allowed) ORDER BY e.id LIMIT 1001").map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![edge_id, scope], |r| {
                let raw_kind: String = r.get(8)?;
                let kind = EvidenceKind::from_str(&raw_kind).ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        8,
                        rusqlite::types::Type::Text,
                        Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "unknown evidence kind",
                        )),
                    )
                })?;
                Ok(EvidenceInput {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    relative_path: r.get(2)?,
                    artifact_id: r.get(3)?,
                    revision: r.get(4)?,
                    locator: r.get(5)?,
                    content_hash: r.get(6)?,
                    extractor_version: r.get(7)?,
                    kind,
                })
            })
            .map_err(StoreError::sqlite)?;
        let items = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::sqlite)?;
        if items.len() > MAX_RECONCILIATION_RESULTS {
            return Err(StoreError::ReconciliationLimitExceeded {
                limit: MAX_RECONCILIATION_RESULTS,
            });
        }
        Ok(items)
    }

    pub fn contradictions_for_scoped(
        &self,
        subject_id: &str,
        allowed: &BTreeSet<String>,
    ) -> StoreResult<Vec<ContradictionCandidate>> {
        let scope = source_scope_json(allowed)?;
        let mut st = self.conn.prepare("WITH allowed(id) AS (SELECT value FROM json_each(?2)) SELECT a.id,b.id,a.unit FROM graph_claim a JOIN graph_claim b ON a.id<b.id AND a.subject_id=b.subject_id AND a.predicate=b.predicate AND a.scope=b.scope AND a.unit=b.unit AND a.revision=b.revision JOIN nodes subject ON subject.id=a.subject_id WHERE a.subject_id=?1 AND subject.source_id IN (SELECT id FROM allowed) AND EXISTS(SELECT 1 FROM claim_evidence x JOIN evidence e ON e.id=x.evidence_id WHERE x.claim_id=a.id AND e.source_id IN (SELECT id FROM allowed)) AND EXISTS(SELECT 1 FROM claim_evidence x JOIN evidence e ON e.id=x.evidence_id WHERE x.claim_id=b.id AND e.source_id IN (SELECT id FROM allowed)) AND (a.edge_id IS NULL OR EXISTS(SELECT 1 FROM edge_assertions g JOIN nodes n ON n.id=g.to_id WHERE g.id=a.edge_id AND n.source_id IN (SELECT id FROM allowed))) AND (b.edge_id IS NULL OR EXISTS(SELECT 1 FROM edge_assertions g JOIN nodes n ON n.id=g.to_id WHERE g.id=b.edge_id AND n.source_id IN (SELECT id FROM allowed))) AND a.unit IS NOT NULL AND a.revision IS NOT NULL AND json_type(a.value_json) NOT IN ('array','object','null') AND ((json_type(a.value_json) IN ('integer','real') AND json_type(b.value_json) IN ('integer','real')) OR (json_type(a.value_json) IN ('true','false') AND json_type(b.value_json) IN ('true','false')) OR json_type(a.value_json)=json_type(b.value_json)) AND json_extract(a.value_json,'$') IS NOT json_extract(b.value_json,'$') ORDER BY a.id,b.id LIMIT 1001").map_err(StoreError::sqlite)?;
        let rows = st
            .query_map(params![subject_id, scope], |r| {
                Ok(ContradictionCandidate {
                    left_claim_id: r.get(0)?,
                    right_claim_id: r.get(1)?,
                    unit: r.get(2)?,
                })
            })
            .map_err(StoreError::sqlite)?;
        let items = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::sqlite)?;
        if items.len() > MAX_RECONCILIATION_RESULTS {
            return Err(StoreError::ReconciliationLimitExceeded {
                limit: MAX_RECONCILIATION_RESULTS,
            });
        }
        Ok(items)
    }

    pub(crate) fn cleanup_unreferenced_claims(&mut self) -> StoreResult<()> {
        self.conn.execute("DELETE FROM graph_claim WHERE NOT EXISTS (SELECT 1 FROM claim_evidence WHERE claim_id=graph_claim.id)", []).map_err(StoreError::sqlite)?;
        Ok(())
    }
}
