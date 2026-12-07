//! Workspace-scoped query service. Source filtering happens in SQLite before
//! ranking or limiting; callers must open the authorized local registry.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use groundgraph_store::registry::{Registry, Source, Workspace};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fts_text::{fts_all_expr, fts_query_tokens};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidQuery(pub &'static str);

#[derive(Debug, Clone)]
pub struct QueryRequest {
    pub workspace: String,
    pub query: String,
    pub project: Option<String>,
    pub source: Option<String>,
    pub limit: usize,
    pub max_depth: usize,
    pub cursor: Option<String>,
    pub verify_freshness: bool,
}

impl QueryRequest {
    pub fn new(workspace: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            query: query.into(),
            project: None,
            source: None,
            limit: 30,
            max_depth: 3,
            cursor: None,
            verify_freshness: false,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct QueryResult {
    pub node_id: String,
    pub source_id: String,
    pub project_id: Option<String>,
    pub path: Option<String>,
    pub name: Option<String>,
    pub kind: String,
    pub start_line: Option<i64>,
    pub end_line: Option<i64>,
    pub revision: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct QueryResponse {
    pub workspace_id: String,
    pub generation: i64,
    pub freshness: &'static str,
    pub partial: bool,
    pub coverage: crate::freshness::Coverage,
    pub truncated: bool,
    pub warnings: Vec<String>,
    pub results: Vec<QueryResult>,
    pub edges: Vec<QueryEdge>,
    pub next_cursor: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    generation: i64,
    offset: usize,
    scope_hash: String,
}

#[derive(Debug, Serialize)]
pub struct QueryEdge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    pub certainty: String,
    pub status: String,
    pub evidence_ids: Vec<String>,
    pub evidence_truncated: bool,
}

type SourceScope = (Workspace, Vec<Source>, BTreeMap<String, Option<String>>);

pub(crate) fn resolve_scope(
    registry: &Registry,
    workspace: &str,
    project: Option<&str>,
    source: Option<&str>,
) -> Result<SourceScope> {
    let ws = registry.resolve_workspace(workspace)?;
    let project = project
        .map(|p| registry.resolve_project(&ws.id, p))
        .transpose()?;
    let source = source
        .map(|s| registry.resolve_source(&ws.id, s))
        .transpose()?;
    if source.as_ref().is_some_and(|s| !s.enabled) {
        return Err(InvalidQuery("source is disabled").into());
    }
    let registered_sources = registry.list_sources_bounded(&ws.id, None)?;
    if registered_sources.len() > 1000 {
        return Err(InvalidQuery("too many sources in query scope").into());
    }
    // Revision views (T2.03: branch/worktree checkouts of a base source) are
    // excluded from default scope so conflicting copies of the same code never
    // mix; they are queried only by selecting the view as the source.
    let views = registry.view_source_ids(&ws.id)?;
    let sources: Vec<_> = registered_sources
        .into_iter()
        .filter(|s| s.enabled)
        .filter(|s| !views.contains(&s.id) || source.as_ref().is_some_and(|sel| sel.id == s.id))
        .filter(|s| {
            project
                .as_ref()
                .is_none_or(|p| s.project_id.as_deref().is_none_or(|id| id == p.id))
        })
        .filter(|s| source.as_ref().is_none_or(|selected| selected.id == s.id))
        .collect();
    let allowed = sources
        .iter()
        .map(|s| (s.id.clone(), s.project_id.clone()))
        .collect();
    Ok((ws, sources, allowed))
}

pub(crate) struct IndexState {
    pub(crate) generation: i64,
    pub(crate) stale: bool,
    pub(crate) branch_stale: bool,
    pub(crate) revisions: BTreeMap<String, crate::source_revision::SourceRevision>,
}

pub(crate) fn index_state(
    tx: &Transaction<'_>,
    scope: &str,
    sources: &[Source],
) -> Result<IndexState> {
    let generation = tx.query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
        r.get(0)
    })?;
    let stale: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM dirty_journal WHERE source_id IN (SELECT value FROM json_each(?1)))", [scope], |r| r.get(0))?;
    let mut revisions = BTreeMap::new();
    {
        let mut stmt = tx.prepare("SELECT source_id,identity_json FROM source_revision WHERE source_id IN (SELECT value FROM json_each(?1)) ORDER BY source_id LIMIT 1001")?;
        let records = stmt.query_map([scope], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for record in records {
            let (id, json) = record?;
            revisions.insert(id, serde_json::from_str(&json)?);
        }
    }
    let branch_stale = sources
        .iter()
        .filter(|s| revisions.contains_key(&s.id))
        .take(8)
        .any(|s| {
            crate::source_revision::observe(&s.root_path)
                .is_some_and(|current| revisions.get(&s.id) != Some(&current))
        });
    Ok(IndexState {
        generation,
        stale,
        branch_stale,
        revisions,
    })
}

pub(crate) fn state_warnings(state: &IndexState) -> Vec<String> {
    let mut warnings = vec!["source freshness and coverage have not been checked".into()];
    if state.stale {
        warnings.push("some scoped files are stale after an indexing failure".into());
    }
    if state.branch_stale {
        warnings.push("source Git revision or branch changed since indexing".into());
    }
    if state.revisions.len() > 8 {
        warnings.push("Git revision checks are limited to eight sources per query".into());
    }
    warnings
}

#[derive(Serialize)]
pub struct IndexStatus {
    pub workspace_id: String,
    pub indexed: bool,
    pub generation: Option<i64>,
    pub freshness: &'static str,
    pub partial: bool,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
pub struct SourceEvidence {
    pub id: String,
    pub source_id: String,
    pub artifact_id: String,
    pub relative_path: String,
    pub kind: String,
    pub locator: Option<String>,
    pub revision: Option<String>,
    pub content_hash: Option<String>,
}

#[derive(Serialize)]
pub struct EvidenceResponse {
    pub workspace_id: String,
    pub generation: i64,
    pub freshness: &'static str,
    pub partial: bool,
    pub warnings: Vec<String>,
    pub evidence: Option<SourceEvidence>,
}

#[derive(Serialize)]
pub struct ImpactCandidate {
    pub node_id: String,
    pub source_id: String,
    pub path: Option<String>,
    pub kind: String,
    /// Candidate relation only; this does not prove implementation or tests.
    pub method: &'static str,
}

#[derive(Serialize)]
pub struct ImpactResponse {
    pub workspace_id: String,
    pub generation: i64,
    pub freshness: &'static str,
    pub partial: bool,
    pub truncated: bool,
    pub warnings: Vec<String>,
    pub candidates: Vec<ImpactCandidate>,
}

/// Find changed indexed nodes and linked candidates up to three hops.
pub fn impact_analysis(
    registry: &Registry,
    workspace: &str,
    project: Option<&str>,
    source: Option<&str>,
    paths: &[String],
) -> Result<ImpactResponse> {
    if paths.is_empty()
        || paths.len() > 100
        || paths.iter().any(|p| {
            p.is_empty()
                || p.len() > 4096
                || p.contains('\\')
                || std::path::Path::new(p).is_absolute()
                || std::path::Path::new(p)
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
        })
    {
        return Err(InvalidQuery("changed paths must be bounded relative paths").into());
    }
    let (ws, sources, allowed) = resolve_scope(registry, workspace, project, source)?;
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Err(InvalidQuery("workspace graph does not exist; index a source first").into());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = conn.unchecked_transaction()?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let state = index_state(&tx, &scope, &sources)?;
    let mut candidates = BTreeMap::new();
    let mut truncated = false;
    {
        let mut stmt = tx.prepare("SELECT id,source_id,path,kind FROM nodes WHERE path IN (SELECT value FROM json_each(?1)) AND source_id IN (SELECT value FROM json_each(?2)) ORDER BY id LIMIT 101")?;
        let rows = stmt.query_map(params![serde_json::to_string(paths)?, scope], |r| {
            Ok(ImpactCandidate {
                node_id: r.get(0)?,
                source_id: r.get(1)?,
                path: r.get(2)?,
                kind: r.get(3)?,
                method: "changed",
            })
        })?;
        for row in rows {
            let node = row?;
            if candidates.len() == 100 {
                truncated = true;
                break;
            }
            candidates.insert(node.node_id.clone(), node);
        }
    }
    let mut frontier: BTreeSet<String> = candidates.keys().cloned().collect();
    for _ in 0..3 {
        if frontier.is_empty() {
            break;
        }
        let seeds = serde_json::to_string(&frontier)?;
        let mut stmt = tx.prepare("SELECT DISTINCT other.id,other.source_id,other.path,other.kind FROM edge_assertions e JOIN nodes a ON a.id=e.from_id JOIN nodes b ON b.id=e.to_id JOIN nodes other ON other.id=CASE WHEN e.from_id IN (SELECT value FROM json_each(?1)) THEN e.to_id ELSE e.from_id END WHERE (e.from_id IN (SELECT value FROM json_each(?1)) OR e.to_id IN (SELECT value FROM json_each(?1))) AND a.source_id IN (SELECT value FROM json_each(?2)) AND b.source_id IN (SELECT value FROM json_each(?2)) AND (e.source_id IN (SELECT value FROM json_each(?2)) OR EXISTS(SELECT 1 FROM contribution c WHERE c.target_kind='edge' AND c.target_id=e.id AND c.source_id IN (SELECT value FROM json_each(?2))) OR EXISTS(SELECT 1 FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id JOIN evidence ev ON ev.id=ce.evidence_id WHERE c.edge_id=e.id AND ev.source_id IN (SELECT value FROM json_each(?2)))) ORDER BY other.id LIMIT 101")?;
        let rows = stmt.query_map(params![seeds, scope], |r| {
            Ok(ImpactCandidate {
                node_id: r.get(0)?,
                source_id: r.get(1)?,
                path: r.get(2)?,
                kind: r.get(3)?,
                method: "linked_candidate",
            })
        })?;
        let mut next = BTreeSet::new();
        for row in rows {
            let node = row?;
            if !candidates.contains_key(&node.node_id) {
                if candidates.len() == 100 {
                    truncated = true;
                    break;
                }
                next.insert(node.node_id.clone());
                candidates.insert(node.node_id.clone(), node);
            }
        }
        frontier = next;
        if truncated {
            break;
        }
    }
    tx.commit()?;
    let mut warnings = state_warnings(&state);
    warnings
        .push("impact is limited to three hops; missing candidates do not prove absence".into());
    if truncated {
        warnings.push("impact candidate limit reached".into());
    }
    Ok(ImpactResponse {
        workspace_id: ws.id,
        generation: state.generation,
        freshness: if state.stale || state.branch_stale {
            "stale"
        } else {
            "unknown"
        },
        partial: true,
        truncated,
        warnings,
        candidates: candidates.into_values().collect(),
    })
}

/// Return a bounded locator for evidence owned by an authorized source.
/// Missing and out-of-scope IDs have the same response.
pub fn get_source_evidence(
    registry: &Registry,
    workspace: &str,
    project: Option<&str>,
    source: Option<&str>,
    evidence_id: &str,
) -> Result<EvidenceResponse> {
    if evidence_id.is_empty() || evidence_id.len() > 4096 {
        return Err(InvalidQuery("invalid evidence id").into());
    }
    let (ws, sources, allowed) = resolve_scope(registry, workspace, project, source)?;
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Err(InvalidQuery("workspace graph does not exist; index a source first").into());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = conn.unchecked_transaction()?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let state = index_state(&tx, &scope, &sources)?;
    let mut result = tx.query_row("SELECT e.id,e.source_id,e.artifact_id,e.path,e.kind,CASE WHEN json_valid(e.metadata_json) THEN json_extract(e.metadata_json,'$.locator') END,CASE WHEN json_valid(e.metadata_json) THEN json_extract(e.metadata_json,'$.revision') END,e.hash FROM evidence e JOIN nodes n ON n.id=e.artifact_id AND n.source_id=e.source_id WHERE e.id=?1 AND e.source_id IN (SELECT value FROM json_each(?2)) AND length(e.path) BETWEEN 1 AND 4096 AND length(e.artifact_id)<=4096 AND length(e.kind)<=256 AND length(COALESCE(e.hash,''))<=256 AND length(COALESCE(e.metadata_json,''))<=65536", params![evidence_id, scope], |r| {
        Ok(SourceEvidence { id:r.get(0)?, source_id:r.get(1)?, artifact_id:r.get(2)?, relative_path:r.get(3)?, kind:r.get(4)?, locator:r.get(5)?, revision:r.get(6)?, content_hash:r.get(7)? })
    }).optional()?;
    if let Some(evidence) = &result {
        let path = std::path::Path::new(&evidence.relative_path);
        let owner = sources
            .iter()
            .find(|source| source.id == evidence.source_id);
        let confined = owner.is_some_and(|source| {
            source.root_path.canonicalize().ok().as_ref() == Some(&source.root_path)
                && source
                    .root_path
                    .join(path)
                    .canonicalize()
                    .ok()
                    .is_some_and(|resolved| {
                        resolved.starts_with(&source.root_path) && resolved.is_file()
                    })
        });
        if !confined
            || evidence.relative_path.contains('\\')
            || path.is_absolute()
            || path
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            result = None;
        }
    }
    tx.commit()?;
    Ok(EvidenceResponse {
        workspace_id: ws.id,
        generation: state.generation,
        freshness: if state.stale || state.branch_stale {
            "stale"
        } else {
            "unknown"
        },
        partial: true,
        warnings: state_warnings(&state),
        evidence: result,
    })
}

pub fn workspace_status(
    registry: &Registry,
    workspace: &str,
    project: Option<&str>,
    source: Option<&str>,
) -> Result<IndexStatus> {
    let (ws, sources, allowed) = resolve_scope(registry, workspace, project, source)?;
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Ok(IndexStatus {
            workspace_id: ws.id,
            indexed: false,
            generation: None,
            freshness: "unknown",
            partial: true,
            warnings: vec!["workspace has not been indexed".into()],
        });
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = conn.unchecked_transaction()?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let state = index_state(&tx, &scope, &sources)?;
    tx.commit()?;
    Ok(IndexStatus {
        workspace_id: ws.id,
        indexed: true,
        generation: Some(state.generation),
        freshness: if state.stale || state.branch_stale {
            "stale"
        } else {
            "unknown"
        },
        partial: true,
        warnings: state_warnings(&state),
    })
}

/// Workspace and source-scoped graph counts; freshness is conservative.
#[derive(Debug, Serialize)]
pub struct GraphStats {
    pub workspace_id: String,
    pub indexed: bool,
    pub generation: Option<i64>,
    pub freshness: &'static str,
    pub partial: bool,
    pub node_count: i64,
    pub edge_count: i64,
    pub evidence_count: i64,
    pub warnings: Vec<String>,
}

pub fn workspace_stats(
    registry: &Registry,
    workspace: &str,
    project: Option<&str>,
    source: Option<&str>,
) -> Result<GraphStats> {
    let (ws, sources, allowed) = resolve_scope(registry, workspace, project, source)?;
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Ok(GraphStats {
            workspace_id: ws.id,
            indexed: false,
            generation: None,
            freshness: "unknown",
            partial: true,
            node_count: 0,
            edge_count: 0,
            evidence_count: 0,
            warnings: vec!["workspace has not been indexed".into()],
        });
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = conn.unchecked_transaction()?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let state = index_state(&tx, &scope, &sources)?;
    let node_count = tx.query_row(
        "SELECT COUNT(*) FROM nodes WHERE source_id IN (SELECT value FROM json_each(?1))",
        [&scope],
        |r| r.get(0),
    )?;
    let edge_count = tx.query_row("SELECT COUNT(*) FROM edge_assertions e JOIN nodes a ON a.id=e.from_id JOIN nodes b ON b.id=e.to_id WHERE a.source_id IN (SELECT value FROM json_each(?1)) AND b.source_id IN (SELECT value FROM json_each(?1)) AND (e.source_id IN (SELECT value FROM json_each(?1)) OR EXISTS(SELECT 1 FROM contribution c WHERE c.target_kind='edge' AND c.target_id=e.id AND c.source_id IN (SELECT value FROM json_each(?1))) OR EXISTS(SELECT 1 FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id JOIN evidence ev ON ev.id=ce.evidence_id WHERE c.edge_id=e.id AND ev.source_id IN (SELECT value FROM json_each(?1))))", [&scope], |r| r.get(0))?;
    let evidence_count = tx.query_row(
        "SELECT COUNT(*) FROM evidence WHERE source_id IN (SELECT value FROM json_each(?1))",
        [&scope],
        |r| r.get(0),
    )?;
    tx.commit()?;
    Ok(GraphStats {
        workspace_id: ws.id,
        indexed: true,
        generation: Some(state.generation),
        freshness: if state.stale || state.branch_stale {
            "stale"
        } else {
            "unknown"
        },
        partial: true,
        node_count,
        edge_count,
        evidence_count,
        warnings: state_warnings(&state),
    })
}

/// Search an existing workspace without opening or indexing source files.
pub fn query_workspace(registry: &Registry, request: &QueryRequest) -> Result<QueryResponse> {
    if request.query.trim().is_empty()
        || request.query.len() > 4096
        || !(1..=100).contains(&request.limit)
        || request.max_depth > 3
    {
        return Err(InvalidQuery("query must be nonempty, limit 1-100 and depth at most 3").into());
    }
    let (ws, sources, allowed) = resolve_scope(
        registry,
        &request.workspace,
        request.project.as_deref(),
        request.source.as_deref(),
    )?;
    let tokens = fts_query_tokens(&request.query);
    if tokens.is_empty() {
        return Err(InvalidQuery("query has no searchable tokens").into());
    }
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Err(InvalidQuery("workspace graph does not exist; index a source first").into());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let tx = conn.unchecked_transaction()?;
    let state = index_state(&tx, &scope, &sources)?;
    let generation = state.generation;
    let revisions = &state.revisions;
    let cursor_key = serde_json::to_vec(&(
        &ws.id,
        ws.policy_version,
        &allowed,
        &request.query,
        request.limit,
        request.max_depth,
        request.verify_freshness,
    ))?;
    let scope_hash = format!("{:x}", Sha256::digest(cursor_key));
    let offset = match &request.cursor {
        Some(raw) if raw.len() <= 512 => {
            let cursor: Cursor =
                serde_json::from_str(raw).map_err(|_| InvalidQuery("invalid query cursor"))?;
            if cursor.generation != generation
                || cursor.scope_hash != scope_hash
                || cursor.offset > 10_000
            {
                return Err(InvalidQuery("query cursor does not match generation or scope").into());
            }
            cursor.offset
        }
        Some(_) => return Err(InvalidQuery("query cursor too long").into()),
        None => 0,
    };
    let fetch = i64::try_from(offset + request.limit + 1)?;
    let map_row = |r: &rusqlite::Row<'_>| {
        let source_id: String = r.get(1)?;
        Ok(QueryResult {
            project_id: allowed.get(&source_id).cloned().flatten(),
            revision: revisions.get(&source_id).map(|v| v.head.clone()),
            node_id: r.get(0)?,
            source_id,
            path: r.get(2)?,
            name: r.get(3)?,
            kind: r.get(4)?,
            start_line: r.get(5)?,
            end_line: r.get(6)?,
        })
    };
    let mut stmt = tx.prepare("SELECT id,source_id,path,name,kind,start_line,end_line FROM nodes WHERE (id=?1 OR name=?1 COLLATE NOCASE) AND source_id IN (SELECT value FROM json_each(?2)) ORDER BY CASE WHEN id=?1 THEN 0 ELSE 1 END,id LIMIT ?3")?;
    let mut rows = stmt
        .query_map(params![request.query.trim(), scope, fetch], map_row)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut seen_results: BTreeSet<String> = rows.iter().map(|r| r.node_id.clone()).collect();
    let mut stmt = tx.prepare("SELECT n.id,n.source_id,n.path,n.name,n.kind,n.start_line,n.end_line FROM node_fts JOIN nodes n ON n.id=node_fts.node_id WHERE node_fts MATCH ?1 AND n.source_id IN (SELECT value FROM json_each(?2)) ORDER BY bm25(node_fts),n.id LIMIT ?3")?;
    for result in stmt.query_map(params![fts_all_expr(&tokens), scope, fetch], map_row)? {
        let result = result?;
        if seen_results.insert(result.node_id.clone()) {
            rows.push(result);
        }
    }
    drop(stmt);
    // Until freshness checks cover the filesystem and revision, do not claim
    // that indexed content represents current source files.
    let truncated = rows.len() > offset + request.limit;
    let next_cursor = if truncated && offset + request.limit <= 10_000 {
        Some(serde_json::to_string(&Cursor {
            generation,
            offset: offset + request.limit,
            scope_hash,
        })?)
    } else {
        None
    };
    rows = rows.into_iter().skip(offset).take(request.limit).collect();
    let mut seen_nodes: BTreeSet<String> = rows.iter().map(|r| r.node_id.clone()).collect();
    let mut frontier = seen_nodes.clone();
    let mut edges = BTreeMap::new();
    let mut traversal_truncated = false;
    for _ in 0..request.max_depth {
        if frontier.is_empty() {
            break;
        }
        let current = serde_json::to_string(&frontier)?;
        let mut stmt = tx.prepare("SELECT e.id,e.from_id,e.to_id,e.kind,e.certainty,e.status FROM edge_assertions e JOIN nodes a ON a.id=e.from_id JOIN nodes b ON b.id=e.to_id WHERE (e.from_id IN (SELECT value FROM json_each(?1)) OR e.to_id IN (SELECT value FROM json_each(?1))) AND a.source_id IN (SELECT value FROM json_each(?2)) AND b.source_id IN (SELECT value FROM json_each(?2)) AND (e.source_id IN (SELECT value FROM json_each(?2)) OR EXISTS(SELECT 1 FROM contribution c WHERE c.target_kind='edge' AND c.target_id=e.id AND c.source_id IN (SELECT value FROM json_each(?2))) OR EXISTS(SELECT 1 FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id JOIN evidence ev ON ev.id=ce.evidence_id WHERE c.edge_id=e.id AND ev.source_id IN (SELECT value FROM json_each(?2)))) ORDER BY e.id LIMIT 501")?;
        let found = stmt
            .query_map(params![current, scope], |r| {
                Ok(QueryEdge {
                    id: r.get(0)?,
                    from_id: r.get(1)?,
                    to_id: r.get(2)?,
                    kind: r.get(3)?,
                    certainty: r.get(4)?,
                    status: r.get(5)?,
                    evidence_ids: Vec::new(),
                    evidence_truncated: false,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut next = BTreeSet::new();
        for edge in found {
            if !edges.contains_key(&edge.id) && edges.len() == 500 {
                traversal_truncated = true;
                break;
            }
            for node in [&edge.from_id, &edge.to_id] {
                if seen_nodes.insert(node.clone()) {
                    next.insert(node.clone());
                }
            }
            edges.insert(edge.id.clone(), edge);
        }
        frontier = next;
        if traversal_truncated {
            break;
        }
    }
    let mut evidence_truncated = false;
    {
        let mut stmt = tx.prepare("SELECT DISTINCT ev.id FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id JOIN evidence ev ON ev.id=ce.evidence_id WHERE c.edge_id=?1 AND ev.source_id IN (SELECT value FROM json_each(?2)) ORDER BY ev.id LIMIT 21")?;
        for edge in edges.values_mut() {
            let mut ids = stmt
                .query_map(params![edge.id, scope], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            edge.evidence_truncated = ids.len() > 20;
            evidence_truncated |= edge.evidence_truncated;
            ids.truncate(20);
            edge.evidence_ids = ids;
        }
    }
    let coverage = if request.verify_freshness
        && sources.iter().all(|s| {
            state.revisions.get(&s.id).is_none_or(|recorded| {
                crate::source_revision::observe(&s.root_path).as_ref() == Some(recorded)
            })
        }) {
        crate::freshness::verify(&tx, &sources)?
    } else {
        crate::freshness::Coverage::unknown()
    };
    tx.commit()?;
    let mut warnings = state_warnings(&state);
    if coverage.state == "verified" {
        warnings.retain(|w| w != "source freshness and coverage have not been checked");
        warnings.push(
            "File hashes were checked at query time; semantic coverage is not assessed.".into(),
        );
    } else if request.verify_freshness {
        warnings.push("File freshness verification is incomplete or found changes.".into());
    }
    if truncated {
        warnings.push("result limit reached; additional matches omitted".into());
    }
    if traversal_truncated {
        warnings.push("traversal edge limit reached".into());
    }
    if evidence_truncated {
        warnings.push("evidence limit reached".into());
    }
    Ok(QueryResponse {
        workspace_id: ws.id,
        generation,
        freshness: if state.stale || state.branch_stale || coverage.state == "stale" {
            "stale"
        } else if coverage.state == "verified" {
            "current"
        } else {
            "unknown"
        },
        partial: state.stale
            || state.branch_stale
            || coverage.state != "verified"
            || truncated
            || traversal_truncated
            || evidence_truncated,
        coverage,
        truncated: truncated || traversal_truncated || evidence_truncated,
        warnings,
        results: rows,
        edges: edges.into_values().collect(),
        next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use groundgraph_store::registry::SourceKind;

    /// Workspace `w` with enabled sources `a` and `b` under one temp dir.
    fn registry() -> (tempfile::TempDir, Registry) {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = Registry::open(dir.path().join("registry.db")).unwrap();
        reg.create_workspace("w", "W").unwrap();
        for slug in ["a", "b"] {
            let root = dir.path().join(slug);
            std::fs::create_dir_all(&root).unwrap();
            reg.add_source("w", None, slug, &root, SourceKind::Mixed)
                .unwrap();
        }
        (dir, reg)
    }

    fn slugs(sources: &[Source]) -> Vec<&str> {
        let mut v: Vec<&str> = sources.iter().map(|s| s.slug.as_str()).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn request_defaults_are_bounded() {
        let r = QueryRequest::new("w", "login");
        assert_eq!((r.limit, r.max_depth), (30, 3));
        assert!(r.project.is_none() && r.source.is_none() && r.cursor.is_none());
        assert!(!r.verify_freshness, "freshness checks are opt-in");
    }

    #[test]
    fn omitting_the_source_searches_every_enabled_source_in_the_workspace() {
        let (_dir, reg) = registry();
        let (ws, sources, allowed) = resolve_scope(&reg, "w", None, None).unwrap();
        assert_eq!(ws.slug, "w");
        assert_eq!(slugs(&sources), vec!["a", "b"]);
        assert_eq!(allowed.len(), 2);
    }

    #[test]
    fn selecting_a_source_narrows_the_scope_to_it() {
        let (_dir, reg) = registry();
        let (_, sources, allowed) = resolve_scope(&reg, "w", None, Some("a")).unwrap();
        assert_eq!(slugs(&sources), vec!["a"]);
        assert_eq!(allowed.len(), 1);
    }

    #[test]
    fn disabled_sources_are_never_in_scope_and_cannot_be_selected() {
        let (_dir, mut reg) = registry();
        reg.set_source_enabled("w", "b", false).unwrap();
        let (_, sources, _) = resolve_scope(&reg, "w", None, None).unwrap();
        assert_eq!(slugs(&sources), vec!["a"]);
        let err = resolve_scope(&reg, "w", None, Some("b")).unwrap_err();
        assert!(err.to_string().contains("disabled"), "got: {err}");
    }

    #[test]
    fn unknown_workspace_or_source_is_an_error_not_an_empty_scope() {
        let (_dir, reg) = registry();
        assert!(resolve_scope(&reg, "nope", None, None).is_err());
        assert!(resolve_scope(&reg, "w", None, Some("nope")).is_err());
    }

    #[test]
    fn warnings_always_say_freshness_is_unchecked_and_flag_stale_state() {
        let mut state = IndexState {
            generation: 1,
            stale: false,
            branch_stale: false,
            revisions: BTreeMap::new(),
        };
        let w = state_warnings(&state);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("not been checked"));

        state.stale = true;
        state.branch_stale = true;
        let w = state_warnings(&state);
        assert_eq!(w.len(), 3);
        assert!(w.iter().any(|m| m.contains("stale")));
        assert!(w.iter().any(|m| m.contains("revision or branch changed")));
    }

    #[test]
    fn invalid_query_displays_its_message() {
        assert_eq!(InvalidQuery("bad limit").to_string(), "bad limit");
    }
}
