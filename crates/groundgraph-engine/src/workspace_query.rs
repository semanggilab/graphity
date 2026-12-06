//! Workspace-scoped query service. Source filtering happens in SQLite before
//! ranking or limiting; callers must open the authorized local registry.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use groundgraph_store::registry::Registry;
use rusqlite::{params, Connection, OpenFlags};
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

/// Search an existing workspace without opening or indexing source files.
pub fn query_workspace(registry: &Registry, request: &QueryRequest) -> Result<QueryResponse> {
    if request.query.trim().is_empty()
        || request.query.len() > 4096
        || !(1..=100).contains(&request.limit)
        || request.max_depth > 3
    {
        return Err(InvalidQuery("query must be nonempty, limit 1-100 and depth at most 3").into());
    }
    let ws = registry.resolve_workspace(&request.workspace)?;
    let project = request
        .project
        .as_ref()
        .map(|p| registry.resolve_project(&ws.id, p))
        .transpose()?;
    let source = request
        .source
        .as_ref()
        .map(|s| registry.resolve_source(&ws.id, s))
        .transpose()?;
    if source.as_ref().is_some_and(|s| !s.enabled) {
        return Err(InvalidQuery("source is disabled").into());
    }
    let sources: Vec<_> = registry
        .list_sources(&ws.id, None)?
        .into_iter()
        .filter(|s| s.enabled)
        .filter(|s| {
            project
                .as_ref()
                .is_none_or(|p| s.project_id.as_deref().is_none_or(|id| id == p.id))
        })
        .filter(|s| source.as_ref().is_none_or(|selected| selected.id == s.id))
        .collect();
    let allowed: BTreeMap<String, Option<String>> = sources
        .iter()
        .map(|s| (s.id.clone(), s.project_id.clone()))
        .collect();
    if allowed.len() > 1000 {
        return Err(InvalidQuery("too many sources in query scope").into());
    }
    let tokens = fts_query_tokens(&request.query);
    if tokens.is_empty() {
        return Err(InvalidQuery("query has no searchable tokens").into());
    }
    let path = registry.workspace_db_path(&ws);
    if !path.is_file() {
        return Err(InvalidQuery("workspace graph does not exist; index a source first").into());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let tx = conn.unchecked_transaction()?;
    let generation = tx.query_row("SELECT generation FROM graph_state WHERE id=1", [], |r| {
        r.get(0)
    })?;
    let stale: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM dirty_journal WHERE source_id IN (SELECT value FROM json_each(?1)))", [&scope], |r| r.get(0))?;
    let mut revisions = BTreeMap::new();
    {
        let mut stmt = tx.prepare("SELECT source_id,identity_json FROM source_revision WHERE source_id IN (SELECT value FROM json_each(?1)) ORDER BY source_id LIMIT 1001")?;
        let records = stmt.query_map([&scope], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for record in records {
            let (source_id, json) = record?;
            let revision: crate::source_revision::SourceRevision = serde_json::from_str(&json)?;
            revisions.insert(source_id, revision);
        }
    }
    let branch_stale = sources
        .iter()
        .filter(|source| revisions.contains_key(&source.id))
        .take(8)
        .any(|source| {
            crate::source_revision::observe(&source.root_path)
                .is_some_and(|current| revisions.get(&source.id) != Some(&current))
        });
    let cursor_key = serde_json::to_vec(&(
        &ws.id,
        ws.policy_version,
        &allowed,
        &request.query,
        request.limit,
        request.max_depth,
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
    let mut stmt = tx.prepare("SELECT id,source_id,path,name,kind,start_line,end_line FROM nodes WHERE (id=?1 OR name=?1 COLLATE NOCASE) AND source_id IN (SELECT value FROM json_each(?2)) ORDER BY id LIMIT ?3")?;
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
    tx.commit()?;
    let mut warnings = vec!["source freshness and coverage have not been checked".into()];
    if stale {
        warnings.push("some scoped files are stale after an indexing failure".into());
    }
    if branch_stale {
        warnings.push("source Git revision or branch changed since indexing".into());
    }
    if revisions.len() > 8 {
        warnings.push("Git revision checks are limited to eight sources per query".into());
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
        freshness: if stale || branch_stale {
            "stale"
        } else {
            "unknown"
        },
        partial: true,
        truncated: truncated || traversal_truncated || evidence_truncated,
        warnings,
        results: rows,
        edges: edges.into_values().collect(),
        next_cursor,
    })
}
