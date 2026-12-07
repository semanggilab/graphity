//! Historical queries (T2.04): run an FTS/name query against a snapshot that is
//! materialized into a throw-away store (the live graph is never read or
//! modified). Results always carry the snapshot identity and its partial flag.
use anyhow::Result;
use groundgraph_store::{SnapshotInfo, Store};
use serde::Serialize;

use crate::fts_text::{fts_all_expr, fts_query_tokens};

#[derive(Debug, Serialize)]
pub struct HistoricalHit {
    pub node_id: String,
    pub path: Option<String>,
    pub name: Option<String>,
    pub kind: String,
    pub start_line: Option<i64>,
    pub end_line: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct HistoricalResponse {
    pub snapshot_id: String,
    pub label: String,
    pub source_id: String,
    pub revision: Option<String>,
    pub generation: i64,
    pub created_at: String,
    /// True when some files were stale at capture time.
    pub partial: bool,
    pub truncated: bool,
    pub warnings: Vec<String>,
    pub results: Vec<HistoricalHit>,
}

/// Query `snapshot` (id or label) of `store` for `query`, returning at most
/// `limit` (1..=100) hits.
pub fn query_snapshot(
    store: &Store,
    snapshot: &str,
    query: &str,
    limit: usize,
) -> Result<HistoricalResponse> {
    if query.trim().is_empty() || query.len() > 4096 || !(1..=100).contains(&limit) {
        anyhow::bail!("query must be nonempty and limit 1-100");
    }
    let tokens = fts_query_tokens(query);
    if tokens.is_empty() {
        anyhow::bail!("query has no searchable tokens");
    }
    let dir = tempfile::tempdir()?;
    let mut tmp = Store::open(dir.path().join("snapshot.sqlite"))?;
    tmp.migrate()?;
    let info: SnapshotInfo = store.snapshot_materialize(snapshot, &mut tmp)?;
    let map = |r: &rusqlite::Row<'_>| {
        Ok(HistoricalHit {
            node_id: r.get(0)?,
            path: r.get(1)?,
            name: r.get(2)?,
            kind: r.get(3)?,
            start_line: r.get(4)?,
            end_line: r.get(5)?,
        })
    };
    let fetch = i64::try_from(limit + 1)?;
    let c = tmp.connection();
    let mut hits: Vec<HistoricalHit> = Vec::new();
    let mut st = c.prepare("SELECT id,path,name,kind,start_line,end_line FROM nodes WHERE source_id=?1 AND (id=?2 OR name=?2 COLLATE NOCASE) ORDER BY id LIMIT ?3")?;
    for h in st.query_map(rusqlite::params![info.source_id, query.trim(), fetch], map)? {
        hits.push(h?);
    }
    let mut st = c.prepare("SELECT n.id,n.path,n.name,n.kind,n.start_line,n.end_line FROM node_fts JOIN nodes n ON n.id=node_fts.node_id WHERE node_fts MATCH ?1 AND n.source_id=?2 ORDER BY bm25(node_fts),n.id LIMIT ?3")?;
    for h in st.query_map(
        rusqlite::params![fts_all_expr(&tokens), info.source_id, fetch],
        map,
    )? {
        let h = h?;
        if !hits.iter().any(|x| x.node_id == h.node_id) {
            hits.push(h);
        }
    }
    let truncated = hits.len() > limit;
    hits.truncate(limit);
    let mut warnings = vec![
        "historical result: reflects the indexed graph at snapshot time, not the current files"
            .to_string(),
    ];
    if info.partial() {
        warnings.push(format!(
            "{} file(s) were stale when this snapshot was captured",
            info.stale_files
        ));
    }
    let partial = info.partial();
    Ok(HistoricalResponse {
        snapshot_id: info.id,
        label: info.label,
        source_id: info.source_id,
        revision: info.revision,
        generation: info.generation,
        created_at: info.created_at,
        partial,
        truncated,
        warnings,
        results: hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("graph.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn rejects_empty_oversized_and_out_of_range_requests() {
        let (_dir, store) = store();
        assert!(query_snapshot(&store, "s", "", 10).is_err(), "empty query");
        assert!(
            query_snapshot(&store, "s", "   ", 10).is_err(),
            "blank query"
        );
        assert!(query_snapshot(&store, "s", &"a".repeat(4097), 10).is_err());
        assert!(query_snapshot(&store, "s", "login", 0).is_err(), "limit 0");
        assert!(
            query_snapshot(&store, "s", "login", 101).is_err(),
            "limit 101"
        );
    }

    #[test]
    fn rejects_a_query_with_no_searchable_tokens() {
        let (_dir, store) = store();
        let err = query_snapshot(&store, "s", "!!! ???", 10).unwrap_err();
        assert!(err.to_string().contains("searchable"), "got: {err}");
    }

    #[test]
    fn unknown_snapshot_is_an_error_not_an_empty_result() {
        let (_dir, store) = store();
        assert!(
            query_snapshot(&store, "no-such-snapshot", "login", 10).is_err(),
            "a missing snapshot must not look like zero hits"
        );
    }
}
