//! T1.09.A — workspace relationship resolver.
//!
//! Turns the explicit mentions stored on document sections (ids, paths,
//! qualified symbols, API calls; see [`crate::refs`]) into links to nodes of
//! *any* authorized source in the workspace, with these rules:
//!
//! * **Exact first.** A mention with exactly one matching target becomes a
//!   proposed edge. Name-only symbol matches and path suffix matches remain
//!   candidates because they do not establish identity.
//! * **Ambiguity is preserved.** Several matching targets (for example the same
//!   path in two repositories) produce *no* edge: the mention is recorded as
//!   `ambiguous` with all candidates. No proximity or recency tie-break.
//! * **Bounded inference only for unmatched symbols.** FTS proposes at most
//!   `max_candidates`; an optional ranker may pick one, which must be among them.
//!   The result is a `Candidate`/`Proposed` edge, never a fact. Unmatched ids,
//!   paths and API calls are never guessed.
//! * **Scope before retrieval.** Only nodes of `allowed_sources` are indexed,
//!   searched or returned as candidates.
//! * **Dependency tracking.** Results are tied to the graph generation and
//!   scope; any committed change (including a newly added target for a
//!   previously unresolved mention, or a removed target) re-resolves, and every
//!   resolver edge is replaced wholesale so a stale link cannot outlive its
//!   target or mention. Edges of other indexers (declarations) are untouched.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{anyhow, Result};
use graphity_core::EvidenceKind;
use graphity_core::{
    ArtifactId, Confidence, EdgeAssertion, EdgeCertainty, EdgeKind, EdgeSource, EdgeStatus,
};
use graphity_store::reconciliation::{ClaimContribution, ClaimInput, ClaimMethod, EvidenceInput};
use graphity_store::{RefRow, Resolution, Store, RESOLVER_INDEXER};
use serde::Serialize;

use crate::fts_text::fts_tokens;
use crate::refs::{api_key, is_id, Mention, MentionKind};

/// Fixed, explicitly NOT a calibrated probability.
const CANDIDATE_CONFIDENCE: f32 = 0.4;

#[derive(Debug, Clone)]
pub struct ResolveOptions {
    /// `None` = every source in the workspace graph.
    pub allowed_sources: Option<BTreeSet<String>>,
    pub max_candidates: usize,
    pub max_mentions: usize,
    pub max_ranker_calls: usize,
    /// Re-resolve even if generation and scope are unchanged.
    pub force: bool,
}

impl Default for ResolveOptions {
    fn default() -> Self {
        Self {
            allowed_sources: None,
            max_candidates: 5,
            max_mentions: 50_000,
            max_ranker_calls: 20,
            force: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub label: String,
    pub source_id: String,
    pub path: String,
}

pub struct RankQuery<'a> {
    pub mention: &'a str,
    pub from_label: &'a str,
    pub from_path: &'a str,
}

/// Optional bounded disambiguator for *unmatched symbols* (for example a model
/// behind a budget). Its answer must be one of the offered candidate ids.
pub trait CandidateRanker {
    fn choose(
        &mut self,
        q: &RankQuery<'_>,
        candidates: &[Candidate],
    ) -> Result<Option<String>, String>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveReport {
    pub skipped_unchanged: bool,
    pub mentions: usize,
    pub resolved: usize,
    pub ambiguous: usize,
    pub unresolved: usize,
    pub edges: usize,
    pub ranker_calls: usize,
    pub ranker_rejected: usize,
    /// More mentions existed than `max_mentions`: the result is partial.
    pub truncated: bool,
}

struct Info {
    id: String,
    source_id: String,
    kind: String,
    path: String,
    label: String,
    anchor: String,
    content_hash: String,
}

fn norm_sym(s: &str) -> String {
    s.to_lowercase().replace("::", ".").replace('#', ".")
}

fn scope_key(o: &ResolveOptions) -> String {
    serde_json::json!({
        "sources": o.allowed_sources,
        "max_candidates": o.max_candidates,
        "max_mentions": o.max_mentions,
        "max_ranker_calls": o.max_ranker_calls,
    })
    .to_string()
}

#[derive(Default)]
struct Index {
    ids: HashMap<String, Vec<usize>>,
    paths: HashMap<String, Vec<usize>>,
    syms: HashMap<String, Vec<usize>>,
    apis: HashMap<String, Vec<usize>>,
    by_id: HashMap<String, usize>,
}

fn push(map: &mut HashMap<String, Vec<usize>>, key: String, i: usize) {
    let v = map.entry(key).or_default();
    if !v.contains(&i) {
        v.push(i);
    }
}

fn build_index(nodes: &[Info]) -> Index {
    let mut ix = Index::default();
    for (i, n) in nodes.iter().enumerate() {
        ix.by_id.insert(n.id.clone(), i);
        if n.kind == "file" {
            let segs: Vec<&str> = n.path.split('/').collect();
            for s in 0..segs.len() {
                push(&mut ix.paths, segs[s..].join("/").to_lowercase(), i);
            }
            continue;
        }
        let label = n.label.trim();
        if !label.is_empty() {
            push(&mut ix.ids, label.to_lowercase(), i);
            if let Some(first) = label.split_whitespace().next() {
                let first = first.trim_matches(|c: char| ",.;:()".contains(c));
                if is_id(first) {
                    push(&mut ix.ids, first.to_lowercase(), i);
                }
            }
            push(&mut ix.syms, norm_sym(label), i);
        }
        if !n.anchor.is_empty() {
            push(&mut ix.syms, norm_sym(&n.anchor), i);
            if let Some(rest) = n.anchor.strip_prefix("op:") {
                if let Some((m, route)) = rest.split_once(':') {
                    push(&mut ix.apis, api_key(m, route), i);
                }
            } else if let Some((_, tail)) = n.anchor.rsplit_once(':') {
                push(&mut ix.syms, norm_sym(tail), i);
            }
        }
    }
    ix
}

fn candidate(n: &Info) -> Candidate {
    Candidate {
        id: n.id.clone(),
        label: n.label.clone(),
        source_id: n.source_id.clone(),
        path: n.path.clone(),
    }
}

/// Resolve cross-source references. Other indexers may commit while this one
/// computes, which makes the store refuse the (now stale) result with
/// `ResolutionGenerationChanged`; recompute against the newer generation a
/// bounded number of times instead of failing the whole ingest.
pub fn resolve_workspace(
    store: &mut Store,
    opts: &ResolveOptions,
    ranker: Option<&mut dyn CandidateRanker>,
) -> Result<ResolveReport> {
    // A caller-supplied ranker is consumed by one attempt; only the
    // deterministic (ranker-less) resolution is retried.
    if ranker.is_some() {
        return resolve_workspace_once(store, opts, ranker);
    }
    const ATTEMPTS: usize = 8;
    let mut attempt = 1;
    loop {
        match resolve_workspace_once(store, opts, None) {
            Err(e)
                if attempt < ATTEMPTS
                    && matches!(
                        e.downcast_ref::<graphity_store::StoreError>(),
                        Some(graphity_store::StoreError::ResolutionGenerationChanged { .. })
                    ) =>
            {
                attempt += 1;
            }
            other => return other,
        }
    }
}

fn resolve_workspace_once(
    store: &mut Store,
    opts: &ResolveOptions,
    mut ranker: Option<&mut dyn CandidateRanker>,
) -> Result<ResolveReport> {
    let generation = store.current_generation()?;
    let scope = format!("{}|ranker:{}", scope_key(opts), ranker.is_some());
    // Rankers have no stable version contract yet; never reuse a prior ranker
    // result as though a different instance or policy were identical.
    if !opts.force
        && ranker.is_none()
        && store.resolver_state()? == Some((generation, scope.clone()))
    {
        return Ok(ResolveReport {
            skipped_unchanged: true,
            ..Default::default()
        });
    }
    // 1. Scope first: only authorized nodes are loaded, indexed or searched.
    let mut nodes: Vec<Info> = Vec::new();
    let mut mention_rows: Vec<(usize, Vec<Mention>)> = Vec::new();
    {
        let allowed_json = opts
            .allowed_sources
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let mut st = store.connection().prepare(
            "SELECT id, source_id, kind, COALESCE(path,''), COALESCE(name,''), COALESCE(stable_key,''), metadata_json, COALESCE(content_hash,'') \
             FROM nodes WHERE source_id IS NOT NULL AND (?1 IS NULL OR source_id IN (SELECT value FROM json_each(?1))) ORDER BY id",
        )?;
        let rows = st.query_map([allowed_json], |r| {
            Ok((
                Info {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    kind: r.get(2)?,
                    path: r.get(3)?,
                    label: r.get(4)?,
                    anchor: r.get(5)?,
                    content_hash: r.get(7)?,
                },
                r.get::<_, Option<String>>(6)?,
            ))
        })?;
        for row in rows {
            let (info, meta) = row?;
            let idx = nodes.len();
            if let Some(m) = meta.and_then(|m| serde_json::from_str::<serde_json::Value>(&m).ok()) {
                if let Some(ms) = m
                    .get("mentions")
                    .and_then(|v| serde_json::from_value::<Vec<Mention>>(v.clone()).ok())
                {
                    if !ms.is_empty() && info.kind == "doc_section" {
                        mention_rows.push((idx, ms));
                    }
                }
            }
            nodes.push(info);
        }
    }
    let ix = build_index(&nodes);
    let files: BTreeMap<(&str, &str), (&str, &str)> = nodes
        .iter()
        .filter(|n| n.kind == "file")
        .map(|n| {
            (
                (n.source_id.as_str(), n.path.as_str()),
                (n.id.as_str(), n.content_hash.as_str()),
            )
        })
        .collect();
    let mut report = ResolveReport::default();
    let mut refs: Vec<RefRow> = Vec::new();
    let mut edges: BTreeMap<String, EdgeAssertion> = BTreeMap::new();
    let mut claims: Vec<ClaimContribution> = Vec::new();
    let max_c = opts.max_candidates.max(1);

    'outer: for (from, mentions) in &mention_rows {
        let src = &nodes[*from];
        for m in mentions {
            if report.mentions >= opts.max_mentions {
                report.truncated = true;
                break 'outer;
            }
            report.mentions += 1;
            let hits: Vec<usize> = match m.k {
                MentionKind::Id => ix.ids.get(&m.t.to_lowercase()),
                MentionKind::Path => ix.paths.get(&m.t.trim_start_matches("./").to_lowercase()),
                MentionKind::Symbol => ix.syms.get(&norm_sym(&m.t)),
                MentionKind::Api => {
                    m.t.split_once(' ')
                        .and_then(|(me, ro)| ix.apis.get(&api_key(me, ro)))
                }
            }
            .map(|v| v.to_vec())
            .unwrap_or_default();
            let had_hits = !hits.is_empty();
            // never link a mention to its own section or file
            let others: Vec<usize> = hits
                .into_iter()
                .filter(|j| {
                    *j != *from
                        && !(nodes[*j].source_id == src.source_id && nodes[*j].path == src.path)
                })
                .collect();
            if had_hits && others.is_empty() {
                // the text only names itself (e.g. a heading defining its own id)
                report.mentions -= 1;
                continue;
            }
            let method = if m.k == MentionKind::Api {
                "api"
            } else {
                "exact"
            };
            let (state, used, target, cands): (&str, &str, Option<usize>, Vec<usize>) =
                match others.len() {
                    1 => ("resolved", method, Some(others[0]), others),
                    0 => ("unresolved", "none", None, vec![]),
                    _ => ("ambiguous", method, None, others),
                };
            let (mut state, mut used, mut target, mut cands) = (state, used, target, cands);
            let mut certainty = EdgeCertainty::Fact;
            if m.k == MentionKind::Symbol
                || (m.k == MentionKind::Path
                    && target.is_some_and(|j| {
                        !nodes[j]
                            .path
                            .eq_ignore_ascii_case(m.t.trim_start_matches("./"))
                    }))
            {
                certainty = EdgeCertainty::Candidate;
            }
            if state == "unresolved" && m.k == MentionKind::Symbol {
                let fts = fts_candidates(store, &m.t, &ix, &nodes, *from, max_c)?;
                if !fts.is_empty() {
                    cands = fts;
                    used = "fts";
                    if let Some(rk) = ranker.as_deref_mut() {
                        if report.ranker_calls < opts.max_ranker_calls {
                            report.ranker_calls += 1;
                            let offered: Vec<Candidate> =
                                cands.iter().map(|j| candidate(&nodes[*j])).collect();
                            let q = RankQuery {
                                mention: &m.t,
                                from_label: &src.label,
                                from_path: &src.path,
                            };
                            match rk.choose(&q, &offered) {
                                Ok(Some(id)) => match cands.iter().find(|j| nodes[**j].id == id) {
                                    Some(j) => {
                                        state = "resolved";
                                        used = "semantic";
                                        target = Some(*j);
                                        certainty = EdgeCertainty::Candidate;
                                    }
                                    None => report.ranker_rejected += 1, // not among the offered candidates
                                },
                                Ok(None) => {}
                                Err(_) => report.ranker_rejected += 1,
                            }
                        }
                    }
                }
            }
            match state {
                "resolved" => report.resolved += 1,
                "ambiguous" => report.ambiguous += 1,
                _ => report.unresolved += 1,
            }
            let cand_json = serde_json::to_string(
                &cands
                    .iter()
                    .take(max_c)
                    .map(|j| candidate(&nodes[*j]))
                    .collect::<Vec<_>>(),
            )?;
            refs.push(RefRow {
                from_id: src.id.clone(),
                mention: m.t.clone(),
                kind: m.k.as_str().to_string(),
                state: state.to_string(),
                method: used.to_string(),
                target_id: target.map(|j| nodes[j].id.clone()),
                candidates_json: cand_json,
            });
            if let Some(j) = target {
                let mut e = EdgeAssertion::declared(
                    ArtifactId::new(src.id.clone()),
                    ArtifactId::new(nodes[j].id.clone()),
                    EdgeKind::References,
                    EdgeSource::Markdown,
                );
                e.certainty = certainty;
                e.status = EdgeStatus::Proposed;
                if certainty == EdgeCertainty::Candidate {
                    e.confidence = Confidence::new(CANDIDATE_CONFIDENCE);
                }
                e.evidence_json = Some(
                    serde_json::json!({"mention": m.t, "kind": m.k.as_str(), "from": src.path})
                        .to_string(),
                );
                e.source_file = Some(src.path.clone());
                e.indexer = Some(RESOLVER_INDEXER.into());
                e.metadata_json = Some(
                    serde_json::json!({"method": used, "mention": m.t, "verified": false})
                        .to_string(),
                );
                let (artifact_id, hash) =
                    files
                        .get(&(src.source_id.as_str(), src.path.as_str()))
                        .ok_or_else(|| anyhow!("resolver source artifact is missing"))?;
                let evidence_key = crate::structured_extract::content_hash(
                    format!("{}\0{}\0{}", src.id, m.k.as_str(), m.t).as_bytes(),
                );
                claims.push(ClaimContribution {
                    claim: ClaimInput {
                        subject_id: src.id.clone(),
                        edge_id: Some(e.id.to_string()),
                        predicate: "references".into(),
                        value_json: serde_json::json!(nodes[j].id).to_string(),
                        scope: "workspace".into(),
                        unit: None,
                        revision: None,
                        method: if certainty == EdgeCertainty::Candidate {
                            ClaimMethod::Inferred
                        } else {
                            ClaimMethod::Explicit
                        },
                    },
                    evidence: EvidenceInput {
                        id: format!("resolver-evidence::{evidence_key}"),
                        source_id: src.source_id.clone(),
                        relative_path: src.path.clone(),
                        artifact_id: (*artifact_id).into(),
                        revision: None,
                        locator: format!("section:{}", src.anchor),
                        content_hash: (*hash).into(),
                        extractor_version: "resolver-v1".into(),
                        kind: EvidenceKind::DocSection,
                    },
                });
                match edges.get(&e.id.to_string()) {
                    Some(old) if old.certainty == EdgeCertainty::Fact => {}
                    _ => {
                        edges.insert(e.id.to_string(), e);
                    }
                }
            }
        }
    }
    report.edges = edges.len();
    let res = Resolution {
        edges: edges.into_values().collect(),
        refs,
        claims,
        allowed_sources: opts.allowed_sources.clone(),
    };
    store.replace_resolution(&res, generation, &scope)?;
    Ok(report)
}

/// FTS candidates for an unmatched symbol, restricted to authorized nodes and
/// never from the mentioning file.
fn fts_candidates(
    store: &Store,
    mention: &str,
    ix: &Index,
    nodes: &[Info],
    from: usize,
    max: usize,
) -> Result<Vec<usize>> {
    let toks = fts_tokens(mention);
    if toks.is_empty() {
        return Ok(vec![]);
    }
    let q = toks
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ");
    let allowed: BTreeSet<&str> = nodes.iter().map(|n| n.source_id.as_str()).collect();
    let allowed_json = serde_json::to_string(&allowed)?;
    let mut st = store.connection().prepare(
        "SELECT node_fts.node_id FROM node_fts JOIN nodes ON nodes.id=node_fts.node_id \
         WHERE node_fts MATCH ?1 AND nodes.source_id IN (SELECT value FROM json_each(?2)) \
         ORDER BY rank LIMIT 50",
    )?;
    let rows = st.query_map(rusqlite::params![q, allowed_json], |r| {
        r.get::<_, String>(0)
    })?;
    let src = &nodes[from];
    let mut out = Vec::new();
    for row in rows {
        let id = row?;
        if let Some(&j) = ix.by_id.get(&id) {
            if j != from
                && !(nodes[j].source_id == src.source_id && nodes[j].path == src.path)
                && !out.contains(&j)
            {
                out.push(j);
                if out.len() >= max {
                    break;
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::{ingest_structural, IngestOptions};

    const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"; // docs repo (project one)
    const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"; // api repo (project two)
    const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc"; // another docs repo

    fn write(root: &std::path::Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    struct Ws {
        db: tempfile::TempDir,
        roots: Vec<(String, tempfile::TempDir)>,
        store: Store,
    }
    impl Ws {
        fn new() -> Self {
            let db = tempfile::tempdir().unwrap();
            let mut store = Store::open(db.path().join("g.sqlite")).unwrap();
            store.migrate().unwrap();
            Self {
                db,
                roots: vec![],
                store,
            }
        }
        fn add(&mut self, id: &str, files: &[(&str, &str)]) {
            let r = tempfile::tempdir().unwrap();
            for (p, b) in files {
                write(r.path(), p, b);
            }
            self.roots.push((id.to_string(), r));
            self.ingest(id);
        }
        fn ingest(&mut self, id: &str) {
            let root = self
                .roots
                .iter()
                .find(|r| r.0 == id)
                .unwrap()
                .1
                .path()
                .to_path_buf();
            ingest_structural(&mut self.store, id, &root, &IngestOptions::default()).unwrap();
        }
        fn put(&mut self, id: &str, rel: &str, body: &str) {
            write(
                self.roots.iter().find(|r| r.0 == id).unwrap().1.path(),
                rel,
                body,
            );
            self.ingest(id);
        }
        fn resolve(&mut self) -> ResolveReport {
            resolve_workspace(&mut self.store, &ResolveOptions::default(), None).unwrap()
        }
        fn rows(&self, state: &str) -> Vec<RefRow> {
            let allowed = self.roots.iter().map(|r| r.0.clone()).collect();
            self.store
                .reference_rows_scoped(Some(state), &allowed)
                .unwrap()
        }
        fn resolver_edges(&self) -> Vec<(String, String, String)> {
            let mut st = self
                .store
                .connection()
                .prepare("SELECT from_id, to_id, certainty FROM edge_assertions WHERE indexer='resolver' ORDER BY id")
                .unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        }
    }

    const REQS: &str = "# R09 Relationship resolver\n\nResolves explicit links.\n\n# R10 Evidence\n\nReconciles evidence.\n";
    const GUIDE: &str = "# Guide\n\nThe resolver implements R09. See `docs/shared.md`, GET /invoices/{id} and `table:invoices`.\n";
    const API: &str = "openapi: 3.0.0\ninfo:\n  title: Billing\npaths:\n  /invoices/{invoiceId}:\n    get:\n      summary: One invoice\n";
    const SQL: &str = "CREATE TABLE invoices (id INTEGER);\n";

    fn cross_repo() -> Ws {
        let mut w = Ws::new();
        w.add(
            A,
            &[("guide.md", GUIDE), ("docs/shared.md", "# Shared\n\nA\n")],
        );
        w.add(
            B,
            &[
                ("reqs.md", REQS),
                ("openapi.yaml", API),
                ("schema.sql", SQL),
            ],
        );
        w
    }

    #[test]
    fn cross_repo_exact_links_and_symbol_candidates_are_unreviewed() {
        let mut w = cross_repo();
        let r = w.resolve();
        assert_eq!(
            (r.mentions, r.resolved, r.ambiguous, r.unresolved),
            (4, 4, 0, 0),
            "{r:?}"
        );
        let e = w.resolver_edges();
        assert_eq!(e.len(), 4);
        assert_eq!(e.iter().filter(|x| x.2 == "fact").count(), 3);
        assert_eq!(e.iter().filter(|x| x.2 == "candidate").count(), 1);
        let to = |s: &str| {
            e.iter()
                .any(|x| x.0.starts_with(A) && x.1 == format!("{B}::{s}"))
        };
        assert!(
            to("doc::reqs.md#r09-relationship-resolver"),
            "id R09 -> requirement heading in another source"
        );
        assert!(
            to("doc::openapi.yaml#op:get:/invoices/{invoiceId}"),
            "template params match across spellings"
        );
        assert!(to("doc::schema.sql#table:invoices"));
        assert!(
            e.iter()
                .any(|x| x.1 == format!("{A}::file::docs/shared.md")),
            "same-source path resolves too"
        );
        // never verified / reviewed automatically
        let st: String = w
            .store
            .connection()
            .query_row(
                "SELECT DISTINCT status FROM edge_assertions WHERE indexer='resolver'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(st, "proposed");
    }

    #[test]
    fn identical_targets_in_two_sources_are_ambiguous_and_never_merged() {
        let mut w = cross_repo();
        w.add(C, &[("docs/shared.md", "# Shared copy\n\nC\n")]);
        let r = w.resolve();
        assert_eq!(r.ambiguous, 1);
        let amb = w.rows("ambiguous");
        assert_eq!(amb.len(), 1);
        assert_eq!(amb[0].mention, "docs/shared.md");
        let c: Vec<serde_json::Value> = serde_json::from_str(&amb[0].candidates_json).unwrap();
        let srcs: BTreeSet<&str> = c.iter().map(|x| x["source_id"].as_str().unwrap()).collect();
        assert_eq!(
            srcs,
            BTreeSet::from([A, C]),
            "all candidates kept, none chosen"
        );
        assert!(amb[0].target_id.is_none());
        assert!(!w
            .resolver_edges()
            .iter()
            .any(|e| e.1.ends_with("file::docs/shared.md")));
    }

    #[test]
    fn unmatched_ids_paths_and_literal_api_calls_are_not_guessed() {
        let mut w = Ws::new();
        w.add(
            A,
            &[(
                "g.md",
                "# G\n\nSee R77, `docs/missing.md` and GET /invoices/42 plus R09.\n",
            )],
        );
        w.add(B, &[("reqs.md", REQS), ("openapi.yaml", API)]);
        let r = w.resolve();
        assert_eq!((r.resolved, r.unresolved), (1, 3), "{r:?}");
        let un: BTreeSet<String> = w
            .rows("unresolved")
            .into_iter()
            .map(|r| r.mention)
            .collect();
        assert_eq!(
            un,
            BTreeSet::from([
                "R77".to_string(),
                "docs/missing.md".into(),
                "GET /invoices/42".into()
            ])
        );
        assert!(
            w.rows("unresolved")
                .iter()
                .all(|r| r.candidates_json == "[]"),
            "no FTS guessing for ids/paths/api"
        );
    }

    #[test]
    fn scope_is_applied_before_retrieval_and_hides_other_sources_completely() {
        let mut w = cross_repo();
        let only_a = ResolveOptions {
            allowed_sources: Some(BTreeSet::from([A.to_string()])),
            ..Default::default()
        };
        let r = resolve_workspace(&mut w.store, &only_a, None).unwrap();
        assert_eq!(
            (r.resolved, r.unresolved),
            (1, 3),
            "only the same-source path resolves"
        );
        let dump = format!("{:?}{:?}", w.rows("unresolved"), w.resolver_edges());
        assert!(
            !dump.contains(B),
            "no id, candidate or edge of the excluded source appears"
        );
        // a different scope is recomputed even if the graph did not change
        let both = resolve_workspace(&mut w.store, &ResolveOptions::default(), None).unwrap();
        assert!(!both.skipped_unchanged);
        assert_eq!(both.resolved, 4);
    }

    #[test]
    fn unchanged_graph_is_skipped_and_new_or_removed_targets_re_resolve() {
        let mut w = Ws::new();
        w.add(A, &[("g.md", "# G\n\nNeeds R09.\n")]);
        assert_eq!(w.resolve().unresolved, 1);
        assert!(w.resolve().skipped_unchanged, "same generation and scope");
        // negative dependency: adding the missing target resolves the old mention
        w.add(B, &[("reqs.md", REQS)]);
        let r = w.resolve();
        assert!(!r.skipped_unchanged);
        assert_eq!((r.resolved, r.unresolved), (1, 0));
        assert_eq!(w.resolver_edges().len(), 1);
        // removing the target source removes the link (no stale edge survives)
        w.store.remove_source(B).unwrap();
        let r = w.resolve();
        assert_eq!((r.resolved, r.unresolved), (0, 1));
        assert!(w.resolver_edges().is_empty());
        // deleting the mentioning section removes its references too
        w.put(A, "g.md", "# G\n\nNothing here.\n");
        w.resolve();
        assert!(w.rows("unresolved").is_empty() && w.resolver_edges().is_empty());
    }

    #[test]
    fn fts_candidates_for_unmatched_symbols_stay_candidates_until_a_valid_ranker_picks_one() {
        let mut w = Ws::new();
        w.add(A, &[("g.md", "# G\n\nCall `invoice_totals` nightly.\n")]);
        w.add(B, &[("notes.md", "# Notes\n\nInvoice totals are computed nightly by the batch job.\n\n# Other\n\nUnrelated text.\n")]);
        // no ranker: candidates listed, no edge
        let r = w.resolve();
        assert_eq!((r.unresolved, r.resolved, r.edges), (1, 0, 0));
        let row = &w.rows("unresolved")[0];
        assert_eq!(row.method, "fts");
        let c: Vec<Candidate> =
            serde_json::from_str::<Vec<serde_json::Value>>(&row.candidates_json)
                .unwrap()
                .into_iter()
                .map(|v| Candidate {
                    id: v["id"].as_str().unwrap().into(),
                    label: v["label"].as_str().unwrap().into(),
                    source_id: v["source_id"].as_str().unwrap().into(),
                    path: v["path"].as_str().unwrap().into(),
                })
                .collect();
        assert!(!c.is_empty() && c.iter().all(|x| x.source_id == B), "{c:?}");

        struct Pick(Option<String>, usize);
        impl CandidateRanker for Pick {
            fn choose(
                &mut self,
                _q: &RankQuery<'_>,
                cands: &[Candidate],
            ) -> Result<Option<String>, String> {
                self.1 += 1;
                Ok(self
                    .0
                    .clone()
                    .or_else(|| cands.first().map(|c| c.id.clone())))
            }
        }
        // a ranker that invents an id is rejected
        let mut bad = Pick(Some("evil::id".into()), 0);
        let r = resolve_workspace(
            &mut w.store,
            &ResolveOptions {
                force: true,
                ..Default::default()
            },
            Some(&mut bad),
        )
        .unwrap();
        assert_eq!((r.ranker_calls, r.ranker_rejected, r.resolved), (1, 1, 0));
        // a valid pick becomes a candidate edge (not a fact), with its method recorded
        let mut ok = Pick(None, 0);
        let r = resolve_workspace(
            &mut w.store,
            &ResolveOptions {
                force: true,
                ..Default::default()
            },
            Some(&mut ok),
        )
        .unwrap();
        assert_eq!((r.resolved, r.edges), (1, 1));
        let e = w.resolver_edges();
        assert_eq!(e[0].2, "candidate");
        let meta: String = w
            .store
            .connection()
            .query_row(
                "SELECT metadata_json FROM edge_assertions WHERE indexer='resolver'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(meta.contains("\"semantic\"") && meta.contains("\"verified\":false"));
        // budget: zero calls allowed -> never asked
        let mut never = Pick(None, 0);
        resolve_workspace(
            &mut w.store,
            &ResolveOptions {
                force: true,
                max_ranker_calls: 0,
                ..Default::default()
            },
            Some(&mut never),
        )
        .unwrap();
        assert_eq!(never.1, 0);
    }

    #[test]
    fn excluded_sources_cannot_consume_the_fts_candidate_limit() {
        let mut w = Ws::new();
        w.add(A, &[("guide.md", "# Guide\n\nSee `invoice_totals`.\n")]);
        let noise = (0..80)
            .map(|i| format!("# Noise {i}\n\ninvoice totals\n\n"))
            .collect::<String>();
        w.add(C, &[("noise.md", &noise)]);
        w.add(
            B,
            &[(
                "notes.md",
                "# Notes\n\nInvoice totals are computed nightly by the batch job.\n",
            )],
        );
        let opts = ResolveOptions {
            allowed_sources: Some(BTreeSet::from([A.into(), B.into()])),
            ..Default::default()
        };
        resolve_workspace(&mut w.store, &opts, None).unwrap();
        let rows = w.rows("unresolved");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].method, "fts",
            "excluded hits must not crowd out authorized candidates"
        );
        assert!(rows[0].candidates_json.contains(B));
        assert!(!rows[0].candidates_json.contains(C));
    }

    #[test]
    fn exact_ties_are_never_sent_to_a_ranker_and_declared_edges_survive() {
        let mut w = cross_repo();
        w.add(C, &[("docs/shared.md", "# Shared copy\n\nC\n")]);
        struct Boom;
        impl CandidateRanker for Boom {
            fn choose(
                &mut self,
                _: &RankQuery<'_>,
                _: &[Candidate],
            ) -> Result<Option<String>, String> {
                panic!("ambiguous exact matches must not be guessed");
            }
        }
        // a declared (non-resolver) edge between the same nodes
        let declared = EdgeAssertion::declared(
            ArtifactId::new(format!("{A}::doc::guide.md#guide")),
            ArtifactId::new(format!("{B}::doc::reqs.md#r09-relationship-resolver")),
            EdgeKind::DeclaresImplementation,
            EdgeSource::ExternalManifest,
        );
        w.store.upsert_edge(&declared).unwrap();
        resolve_workspace(&mut w.store, &ResolveOptions::default(), Some(&mut Boom)).unwrap();
        resolve_workspace(
            &mut w.store,
            &ResolveOptions {
                force: true,
                ..Default::default()
            },
            Some(&mut Boom),
        )
        .unwrap();
        let n: i64 = w
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM edge_assertions WHERE kind='declares_implementation'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "the resolver replaces only its own edges");
    }

    #[test]
    fn resolution_is_deterministic_and_bounded() {
        let dump = |w: &Ws| {
            let allowed = w.roots.iter().map(|r| r.0.clone()).collect();
            (
                w.store.reference_rows_scoped(None, &allowed).unwrap(),
                w.resolver_edges(),
            )
        };
        let mut a = cross_repo();
        a.resolve();
        let mut b = cross_repo();
        b.resolve();
        // different tempdirs, same ids/anchors: identical results
        assert_eq!(dump(&a), dump(&b));
        let r = resolve_workspace(
            &mut a.store,
            &ResolveOptions {
                max_mentions: 2,
                force: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(
            r.truncated && r.mentions == 2,
            "partial result is reported: {r:?}"
        );
        let _ = &a.db;
    }

    #[test]
    fn increasing_the_mention_budget_recomputes_a_partial_resolution() {
        let mut w = cross_repo();
        let first = resolve_workspace(
            &mut w.store,
            &ResolveOptions {
                max_mentions: 1,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(first.truncated);
        let second = resolve_workspace(
            &mut w.store,
            &ResolveOptions {
                max_mentions: 20,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(!second.skipped_unchanged);
        assert_eq!(second.resolved, 4);
    }

    #[test]
    fn adding_a_ranker_recomputes_unresolved_candidates() {
        struct Pick;
        impl CandidateRanker for Pick {
            fn choose(
                &mut self,
                _: &RankQuery<'_>,
                candidates: &[Candidate],
            ) -> Result<Option<String>, String> {
                Ok(candidates.first().map(|candidate| candidate.id.clone()))
            }
        }
        let mut w = Ws::new();
        w.add(A, &[("g.md", "# G\n\nCall `invoice_totals`.\n")]);
        w.add(
            B,
            &[(
                "notes.md",
                "# Notes\n\nInvoice totals are computed nightly.\n",
            )],
        );
        assert_eq!(w.resolve().unresolved, 1);
        let mut ranker = Pick;
        let result =
            resolve_workspace(&mut w.store, &ResolveOptions::default(), Some(&mut ranker)).unwrap();
        assert!(!result.skipped_unchanged);
        assert_eq!((result.ranker_calls, result.resolved), (1, 1));
    }

    #[test]
    fn different_source_sets_do_not_share_a_cache_key() {
        let first = ResolveOptions {
            allowed_sources: Some(BTreeSet::from(["a,b".into()])),
            ..Default::default()
        };
        let second = ResolveOptions {
            allowed_sources: Some(BTreeSet::from(["a".into(), "b".into()])),
            ..Default::default()
        };
        assert_ne!(scope_key(&first), scope_key(&second));
    }
}
