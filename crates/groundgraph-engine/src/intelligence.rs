//! Advanced engineering intelligence (T2.05, R17): traceability coverage, drift,
//! conservative test selection, architecture and security checks.
//!
//! Principles (AGENTS.md section 1): every finding carries the edge/node ids it
//! was derived from; a *linked* test is never reported as a *passing* test; a
//! candidate (inferred) link never counts as verified; missing links are not
//! proof of absence; test selection over-selects and falls back to the full
//! suite whenever coverage is uncertain. All analyses are read-only and bounded.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::Result;
use groundgraph_core::{language_traits::is_code_symbol, NodeKind};
use groundgraph_store::registry::Registry;
use rusqlite::{params, Connection, OpenFlags, Transaction};
use serde::{Deserialize, Serialize};

use crate::workspace_query::{index_state, resolve_scope, state_warnings, InvalidQuery};

pub const MAX_NODES: usize = 100_000;
pub const MAX_EDGES: usize = 400_000;
const MAX_FINDINGS: usize = 500;
const MAX_DEPTH: usize = 4;

#[derive(Debug, Clone)]
pub struct GNode {
    pub id: String,
    pub source_id: String,
    pub path: Option<String>,
    pub name: Option<String>,
    pub kind: String,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub kind: String,
    pub certainty: String,
}

/// A bounded in-memory view of the scoped graph.
#[derive(Debug, Default)]
pub struct Graph {
    pub nodes: BTreeMap<String, GNode>,
    pub edges: Vec<GEdge>,
    pub truncated: bool,
}

/// Optional, owner-supplied rules (JSON). Unknown fields are rejected.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Forbidden dependencies between path prefixes.
    #[serde(default)]
    pub layering: Vec<LayerRule>,
    /// Path prefixes that hold security-relevant code (auth, crypto, ...).
    #[serde(default)]
    pub sensitive_prefixes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerRule {
    pub name: String,
    pub from_prefix: String,
    pub forbidden_prefix: String,
}

impl Rules {
    pub fn parse(json: &str) -> Result<Self> {
        if json.len() > 64 * 1024 {
            return Err(InvalidQuery("rules file too large").into());
        }
        let r: Rules =
            serde_json::from_str(json).map_err(|_| InvalidQuery("invalid rules JSON"))?;
        let ok =
            |s: &str| !s.is_empty() && s.len() <= 512 && !s.contains("..") && !s.starts_with('/');
        if r.layering.len() > 100
            || r.sensitive_prefixes.len() > 100
            || r.layering.iter().any(|l| {
                l.name.is_empty()
                    || l.name.len() > 128
                    || !ok(&l.from_prefix)
                    || !ok(&l.forbidden_prefix)
            })
            || r.sensitive_prefixes.iter().any(|p| !ok(p))
        {
            return Err(InvalidQuery("rules are out of bounds").into());
        }
        Ok(r)
    }
}

const TRACE_KINDS: &[&str] = &[
    "declares_implementation",
    "declares_verification",
    "references",
    "documents",
    "calls",
    "imports",
];
const DEP_KINDS: &[&str] = &["imports", "calls", "references"];

fn strong(c: &str) -> bool {
    c == "fact" || c == "declared"
}

fn node_kind(n: &GNode) -> Option<NodeKind> {
    NodeKind::from_str(&n.kind)
}

fn is_test_node(n: &GNode) -> bool {
    node_kind(n).is_some_and(NodeKind::is_test)
}

fn is_code_node(n: &GNode) -> bool {
    node_kind(n).is_some_and(is_code_symbol)
}

/// `R01`, `REQ-12`, `FR_3`: 1-6 ASCII letters, optional `-`/`_`, then digits.
pub fn is_requirement_id(name: &str) -> bool {
    let first = name
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("");
    let letters = first.chars().take_while(char::is_ascii_alphabetic).count();
    let rest = &first[letters..];
    let rest = rest.strip_prefix(['-', '_']).unwrap_or(rest);
    (1..=6).contains(&letters)
        && first.chars().take(letters).all(|c| c.is_ascii_uppercase())
        && !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_digit())
}

fn is_requirement(n: &GNode) -> bool {
    match node_kind(n) {
        Some(NodeKind::Requirement | NodeKind::AcceptanceCriterion) => true,
        Some(NodeKind::DocSection) => n.name.as_deref().is_some_and(is_requirement_id),
        _ => false,
    }
}

fn adjacency<'a>(g: &'a Graph, kinds: &[&str]) -> BTreeMap<&'a str, Vec<&'a GEdge>> {
    let mut m: BTreeMap<&str, Vec<&GEdge>> = BTreeMap::new();
    for e in g.edges.iter().filter(|e| kinds.contains(&e.kind.as_str())) {
        m.entry(e.from.as_str()).or_default().push(e);
        m.entry(e.to.as_str()).or_default().push(e);
    }
    m
}

fn other<'a>(e: &'a GEdge, me: &str) -> &'a str {
    if e.from == me {
        &e.to
    } else {
        &e.from
    }
}

// ------------------------------------------------------------ traceability

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TraceFinding {
    pub requirement_id: String,
    pub name: Option<String>,
    pub path: Option<String>,
    /// `traced` | `partial` | `missing`
    pub status: &'static str,
    pub missing: Vec<&'static str>,
    pub implementation_node_ids: Vec<String>,
    pub verification_node_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    /// True when links exist only as candidates (inferred, unverified).
    pub candidate_only: bool,
    pub note: &'static str,
}

#[derive(Debug, Serialize)]
pub struct TraceReport {
    pub total: usize,
    pub traced: usize,
    pub partial: usize,
    pub missing: usize,
    pub findings: Vec<TraceFinding>,
    pub truncated: bool,
}

pub fn traceability(g: &Graph) -> TraceReport {
    let adj = adjacency(g, TRACE_KINDS);
    let mut findings = Vec::new();
    for n in g.nodes.values().filter(|n| is_requirement(n)) {
        let (mut imp, mut ver) = (BTreeMap::new(), BTreeMap::new());
        let mut edge_ids = BTreeSet::new();
        for e in adj.get(n.id.as_str()).into_iter().flatten() {
            let Some(o) = g.nodes.get(other(e, &n.id)) else {
                continue;
            };
            let bucket = if is_test_node(o) {
                &mut ver
            } else if is_code_node(o) {
                &mut imp
            } else {
                continue;
            };
            let s = strong(&e.certainty);
            let slot = bucket.entry(o.id.clone()).or_insert(false);
            *slot |= s;
            edge_ids.insert(e.id.clone());
        }
        let strong_imp = imp.values().any(|s| *s);
        let strong_ver = ver.values().any(|s| *s);
        let mut missing = Vec::new();
        if !strong_imp {
            missing.push("implementation");
        }
        if !strong_ver {
            missing.push("verification");
        }
        let any = !imp.is_empty() || !ver.is_empty();
        let status = if missing.is_empty() {
            "traced"
        } else if any {
            "partial"
        } else {
            "missing"
        };
        findings.push(TraceFinding {
            requirement_id: n.id.clone(),
            name: n.name.clone(),
            path: n.path.clone(),
            status,
            missing,
            candidate_only: any && !strong_imp && !strong_ver,
            implementation_node_ids: imp.into_keys().collect(),
            verification_node_ids: ver.into_keys().collect(),
            edge_ids: edge_ids.into_iter().collect(),
            note: "a linked test is not a passing test; a missing link is not proof of absence",
        });
    }
    let count = |s: &str| findings.iter().filter(|f| f.status == s).count();
    let (traced, partial, missing) = (count("traced"), count("partial"), count("missing"));
    let total = findings.len();
    let truncated = total > MAX_FINDINGS;
    // report the gaps first, deterministically
    findings.sort_by(|a, b| {
        (a.status == "traced", &a.requirement_id).cmp(&(b.status == "traced", &b.requirement_id))
    });
    findings.truncate(MAX_FINDINGS);
    TraceReport {
        total,
        traced,
        partial,
        missing,
        findings,
        truncated,
    }
}

// ------------------------------------------------------------------- drift

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DriftFinding {
    /// `implementation_changed` | `requirement_changed` | `linked_node_removed` | `requirement_removed`
    pub kind: &'static str,
    pub requirement_id: String,
    pub node_id: String,
    pub edge_id: String,
    pub detail: String,
}

/// Compare the live graph with a baseline: for every requirement link that
/// existed in the baseline, report when only one side changed (content hash) or
/// the linked node disappeared. Review prompts, not defects.
pub fn drift(baseline: &Graph, live: &Graph) -> Vec<DriftFinding> {
    // Symbols carry no hash of their own: fall back to their file's content hash.
    let file_hash = |g: &Graph, n: &GNode| -> Option<String> {
        n.content_hash.clone().or_else(|| {
            g.nodes
                .values()
                .find(|f| f.kind == "file" && f.source_id == n.source_id && f.path == n.path)
                .and_then(|f| f.content_hash.clone())
        })
    };
    let changed = |id: &str| match (baseline.nodes.get(id), live.nodes.get(id)) {
        (Some(a), Some(b)) => file_hash(baseline, a) != file_hash(live, b),
        _ => false,
    };
    let adj = adjacency(baseline, TRACE_KINDS);
    let mut out = Vec::new();
    for r in baseline.nodes.values().filter(|n| is_requirement(n)) {
        if !live.nodes.contains_key(&r.id) {
            out.push(DriftFinding {
                kind: "requirement_removed",
                requirement_id: r.id.clone(),
                node_id: r.id.clone(),
                edge_id: adj
                    .get(r.id.as_str())
                    .and_then(|v| v.first())
                    .map(|e| e.id.clone())
                    .unwrap_or_default(),
                detail: format!("requirement `{}` existed in the baseline but is gone", r.id),
            });
            continue;
        }
        for e in adj.get(r.id.as_str()).into_iter().flatten() {
            let oid = other(e, &r.id);
            let Some(o) = baseline.nodes.get(oid) else {
                continue;
            };
            if !(is_code_node(o) || is_test_node(o)) {
                continue;
            }
            let (kind, detail) = if !live.nodes.contains_key(oid) {
                (
                    "linked_node_removed",
                    format!("`{oid}` existed in the baseline but is gone"),
                )
            } else if changed(oid) && !changed(&r.id) {
                (
                    "implementation_changed",
                    format!("`{oid}` changed but requirement `{}` did not", r.id),
                )
            } else if changed(&r.id) && !changed(oid) {
                (
                    "requirement_changed",
                    format!("requirement `{}` changed but `{oid}` did not", r.id),
                )
            } else {
                continue;
            };
            out.push(DriftFinding {
                kind,
                requirement_id: r.id.clone(),
                node_id: oid.to_string(),
                edge_id: e.id.clone(),
                detail,
            });
        }
    }
    out.sort_by(|a, b| {
        (&a.requirement_id, &a.node_id, a.kind).cmp(&(&b.requirement_id, &b.node_id, b.kind))
    });
    out.truncate(MAX_FINDINGS);
    out
}

// -------------------------------------------------------- test selection

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CandidateTest {
    pub test_node_id: String,
    pub path: Option<String>,
    pub name: Option<String>,
    /// Node ids from the changed node to the test.
    pub via_nodes: Vec<String>,
    /// Edge ids on the path (evidence).
    pub edge_ids: Vec<String>,
    /// `fact` when every edge is fact/declared, else `candidate`.
    pub certainty: &'static str,
}

#[derive(Debug, Serialize)]
pub struct TestSelection {
    pub changed_paths: Vec<String>,
    pub unindexed_paths: Vec<String>,
    pub candidates: Vec<CandidateTest>,
    /// Run everything: coverage of the change is not established.
    pub fallback_full_suite: bool,
    pub fallback_reasons: Vec<String>,
    pub note: &'static str,
}

/// Conservative selection: tests reachable from the changed nodes over any
/// trace/dependency edge (either direction, candidates included), up to depth 4.
pub fn select_tests(g: &Graph, changed_paths: &[String], index_stale: bool) -> TestSelection {
    let adj = adjacency(g, TRACE_KINDS);
    let mut reasons = Vec::new();
    let mut unindexed = Vec::new();
    let mut found: BTreeMap<String, CandidateTest> = BTreeMap::new();
    let mut seeds_without_tests = Vec::new();
    for p in changed_paths {
        let seeds: Vec<&GNode> = g
            .nodes
            .values()
            .filter(|n| n.path.as_deref() == Some(p.as_str()))
            .collect();
        if seeds.is_empty() {
            unindexed.push(p.clone());
            continue;
        }
        let before = found.len();
        for s in &seeds {
            if is_test_node(s) {
                found.entry(s.id.clone()).or_insert_with(|| CandidateTest {
                    test_node_id: s.id.clone(),
                    path: s.path.clone(),
                    name: s.name.clone(),
                    via_nodes: vec![s.id.clone()],
                    edge_ids: vec![],
                    certainty: "fact",
                });
            }
        }
        // BFS per seed set, remembering the first (shortest) path
        let mut seen: BTreeSet<&str> = seeds.iter().map(|n| n.id.as_str()).collect();
        let mut q: VecDeque<(&str, Vec<&str>, Vec<&GEdge>)> = seeds
            .iter()
            .map(|n| (n.id.as_str(), vec![n.id.as_str()], vec![]))
            .collect();
        while let Some((cur, nodes, edges)) = q.pop_front() {
            if edges.len() >= MAX_DEPTH {
                continue;
            }
            for e in adj.get(cur).into_iter().flatten() {
                let o = other(e, cur);
                if !seen.insert(o) {
                    continue;
                }
                let Some(on) = g.nodes.get(o) else { continue };
                let (mut n2, mut e2) = (nodes.clone(), edges.clone());
                n2.push(o);
                e2.push(e);
                if is_test_node(on) {
                    found.entry(on.id.clone()).or_insert_with(|| CandidateTest {
                        test_node_id: on.id.clone(),
                        path: on.path.clone(),
                        name: on.name.clone(),
                        via_nodes: n2.iter().map(|s| s.to_string()).collect(),
                        edge_ids: e2.iter().map(|x| x.id.clone()).collect(),
                        certainty: if e2.iter().all(|x| strong(&x.certainty)) {
                            "fact"
                        } else {
                            "candidate"
                        },
                    });
                }
                q.push_back((o, n2, e2));
            }
        }
        if found.len() == before && !seeds.iter().any(|s| is_test_node(s)) {
            seeds_without_tests.push(p.clone());
        }
    }
    if changed_paths.is_empty() {
        reasons.push("no changed paths supplied".to_string());
    }
    if !unindexed.is_empty() {
        reasons.push(format!(
            "{} changed path(s) are not in the index",
            unindexed.len()
        ));
    }
    if !seeds_without_tests.is_empty() {
        reasons.push(format!(
            "no candidate test is linked to {} changed path(s)",
            seeds_without_tests.len()
        ));
    }
    if index_stale {
        reasons.push("index is stale or partial for this scope".into());
    }
    if g.truncated {
        reasons.push("graph was truncated by analysis limits".into());
    }
    if !g.nodes.values().any(is_test_node) {
        reasons.push("scope contains no indexed tests".into());
    }
    let mut candidates: Vec<CandidateTest> = found.into_values().collect();
    if candidates.len() > MAX_FINDINGS {
        reasons.push(format!(
            "more than {MAX_FINDINGS} candidate tests; the list is truncated"
        ));
    }
    candidates.truncate(MAX_FINDINGS);
    TestSelection {
        changed_paths: changed_paths.to_vec(),
        unindexed_paths: unindexed,
        candidates,
        fallback_full_suite: !reasons.is_empty(),
        fallback_reasons: reasons,
        note: "candidates are linked tests, not proof of coverage; a selected test's result is not known",
    }
}

// --------------------------------------------- architecture and security

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ArchViolation {
    pub rule: String,
    pub edge_id: String,
    pub from_path: Option<String>,
    pub to_path: Option<String>,
    pub kind: String,
    /// `fact` | `candidate`
    pub certainty: String,
}

pub fn architecture(g: &Graph, rules: &Rules) -> Vec<ArchViolation> {
    let mut out = Vec::new();
    for rule in &rules.layering {
        for e in g
            .edges
            .iter()
            .filter(|e| DEP_KINDS.contains(&e.kind.as_str()))
        {
            let (Some(a), Some(b)) = (g.nodes.get(&e.from), g.nodes.get(&e.to)) else {
                continue;
            };
            let (Some(pa), Some(pb)) = (a.path.as_deref(), b.path.as_deref()) else {
                continue;
            };
            if pa.starts_with(&rule.from_prefix) && pb.starts_with(&rule.forbidden_prefix) {
                out.push(ArchViolation {
                    rule: rule.name.clone(),
                    edge_id: e.id.clone(),
                    from_path: a.path.clone(),
                    to_path: b.path.clone(),
                    kind: e.kind.clone(),
                    certainty: if strong(&e.certainty) {
                        "fact"
                    } else {
                        "candidate"
                    }
                    .into(),
                });
            }
        }
    }
    out.sort_by(|a, b| (&a.rule, &a.edge_id).cmp(&(&b.rule, &b.edge_id)));
    out.truncate(MAX_FINDINGS);
    out
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SecurityFinding {
    pub node_id: String,
    pub path: Option<String>,
    pub name: Option<String>,
    pub finding: &'static str,
    pub note: &'static str,
}

/// Security-relevant code (by configured path prefix) with no linked test within
/// two hops. A heuristic gap report, not a vulnerability finding.
pub fn security(g: &Graph, rules: &Rules) -> Vec<SecurityFinding> {
    let adj = adjacency(g, TRACE_KINDS);
    let mut out = Vec::new();
    for n in g.nodes.values().filter(|n| is_code_node(n)) {
        let Some(p) = n.path.as_deref() else { continue };
        if !rules
            .sensitive_prefixes
            .iter()
            .any(|s| p.starts_with(s.as_str()))
        {
            continue;
        }
        let mut seen: BTreeSet<&str> = BTreeSet::from([n.id.as_str()]);
        let mut frontier = vec![n.id.as_str()];
        let mut tested = false;
        for _ in 0..2 {
            let mut next = Vec::new();
            for cur in frontier {
                for e in adj.get(cur).into_iter().flatten() {
                    let o = other(e, cur);
                    if seen.insert(o) {
                        if g.nodes.get(o).is_some_and(is_test_node) {
                            tested = true;
                        }
                        next.push(o);
                    }
                }
            }
            frontier = next;
        }
        if !tested {
            out.push(SecurityFinding {
                node_id: n.id.clone(),
                path: n.path.clone(),
                name: n.name.clone(),
                finding: "sensitive_code_without_linked_test",
                note: "heuristic gap report; absence of a link is not proof the code is untested",
            });
        }
    }
    out.truncate(MAX_FINDINGS);
    out
}

// ------------------------------------------------------------- orchestration

fn load_graph(tx: &Transaction<'_>, scope: &str) -> Result<Graph> {
    let mut g = Graph::default();
    {
        let mut st = tx.prepare("SELECT id,source_id,path,name,kind,content_hash FROM nodes WHERE source_id IN (SELECT value FROM json_each(?1)) ORDER BY id LIMIT ?2")?;
        let rows = st.query_map(params![scope, i64::try_from(MAX_NODES + 1)?], |r| {
            Ok(GNode {
                id: r.get(0)?,
                source_id: r.get(1)?,
                path: r.get(2)?,
                name: r.get(3)?,
                kind: r.get(4)?,
                content_hash: r.get(5)?,
            })
        })?;
        for n in rows {
            let n = n?;
            if g.nodes.len() == MAX_NODES {
                g.truncated = true;
                break;
            }
            g.nodes.insert(n.id.clone(), n);
        }
    }
    let mut st = tx.prepare("SELECT e.id,e.from_id,e.to_id,e.kind,e.certainty FROM edge_assertions e JOIN nodes a ON a.id=e.from_id JOIN nodes b ON b.id=e.to_id WHERE a.source_id IN (SELECT value FROM json_each(?1)) AND b.source_id IN (SELECT value FROM json_each(?1)) AND e.status != 'deprecated' AND (e.source_id IN (SELECT value FROM json_each(?1)) OR EXISTS(SELECT 1 FROM contribution c WHERE c.target_kind='edge' AND c.target_id=e.id AND c.source_id IN (SELECT value FROM json_each(?1))) OR EXISTS(SELECT 1 FROM graph_claim c JOIN claim_evidence ce ON ce.claim_id=c.id JOIN evidence ev ON ev.id=ce.evidence_id WHERE c.edge_id=e.id AND ev.source_id IN (SELECT value FROM json_each(?1)))) ORDER BY e.id LIMIT ?2")?;
    let rows = st.query_map(params![scope, i64::try_from(MAX_EDGES + 1)?], |r| {
        Ok(GEdge {
            id: r.get(0)?,
            from: r.get(1)?,
            to: r.get(2)?,
            kind: r.get(3)?,
            certainty: r.get(4)?,
        })
    })?;
    for e in rows {
        if g.edges.len() == MAX_EDGES {
            g.truncated = true;
            break;
        }
        g.edges.push(e?);
    }
    Ok(g)
}

#[derive(Debug, Clone, Default)]
pub struct IntelRequest {
    pub workspace: String,
    pub project: Option<String>,
    pub source: Option<String>,
    pub rules: Rules,
    /// Changed repo-relative paths for test selection (empty = skip).
    pub changed_paths: Vec<String>,
    /// Snapshot id/label of the baseline for drift (None = skip).
    pub drift_baseline: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct IntelReport {
    pub workspace_id: String,
    pub generation: i64,
    pub freshness: &'static str,
    pub partial: bool,
    pub warnings: Vec<String>,
    pub traceability: TraceReport,
    pub drift: Option<Vec<DriftFinding>>,
    pub test_selection: Option<TestSelection>,
    pub architecture: Vec<ArchViolation>,
    pub security: Vec<SecurityFinding>,
}

pub fn analyze(registry: &Registry, req: &IntelRequest) -> Result<IntelReport> {
    let (ws, sources, allowed) = resolve_scope(
        registry,
        &req.workspace,
        req.project.as_deref(),
        req.source.as_deref(),
    )?;
    let path = registry.workspace_db_path_checked(&ws)?;
    if !path.is_file() {
        return Err(InvalidQuery("workspace graph does not exist; index a source first").into());
    }
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let scope = serde_json::to_string(&allowed.keys().collect::<Vec<_>>())?;
    let tx = conn.unchecked_transaction()?;
    let state = index_state(&tx, &scope, &sources)?;
    let g = load_graph(&tx, &scope)?;
    tx.commit()?;
    let mut warnings = state_warnings(&state);
    if g.truncated {
        warnings.push("graph exceeded analysis limits; results are partial".into());
    }
    let drift = match &req.drift_baseline {
        Some(snap) => {
            let store = groundgraph_store::Store::open(&path)?;
            let dir = tempfile::tempdir()?;
            let mut tmp = groundgraph_store::Store::open(dir.path().join("baseline.sqlite"))?;
            tmp.migrate()?;
            let info = store.snapshot_materialize(snap, &mut tmp)?;
            if !allowed.contains_key(&info.source_id) {
                return Err(InvalidQuery("baseline snapshot is outside the query scope").into());
            }
            let c2 = Connection::open_with_flags(
                dir.path().join("baseline.sqlite"),
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            let t2 = c2.unchecked_transaction()?;
            let base = load_graph(&t2, &serde_json::to_string(&[&info.source_id])?)?;
            // compare only the baseline's source within the live graph
            let live: Graph = Graph {
                nodes: g
                    .nodes
                    .iter()
                    .filter(|(_, n)| n.source_id == info.source_id)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                edges: g.edges.clone(),
                truncated: g.truncated,
            };
            if info.partial() {
                warnings.push("baseline snapshot was partial (stale files at capture)".into());
            }
            Some(drift(&base, &live))
        }
        None => None,
    };
    let test_selection = (!req.changed_paths.is_empty()).then(|| {
        select_tests(
            &g,
            &req.changed_paths,
            state.stale || state.branch_stale || g.truncated,
        )
    });
    Ok(IntelReport {
        workspace_id: ws.id,
        generation: state.generation,
        freshness: "unknown",
        partial: true,
        warnings,
        traceability: traceability(&g),
        drift,
        test_selection,
        architecture: architecture(&g, &req.rules),
        security: security(&g, &req.rules),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, path: &str, kind: &str) -> GNode {
        GNode {
            id: id.into(),
            source_id: "s".into(),
            path: Some(path.into()),
            name: Some(id.into()),
            kind: kind.into(),
            content_hash: None,
        }
    }

    fn edge(id: &str, from: &str, to: &str, certainty: &str) -> GEdge {
        GEdge {
            id: id.into(),
            from: from.into(),
            to: to.into(),
            kind: "calls".into(),
            certainty: certainty.into(),
        }
    }

    /// `code` (src/a.rs) -- `test` (tests/a.rs), linked with the given certainty.
    fn linked(certainty: &str) -> Graph {
        let mut g = Graph::default();
        for n in [
            node("code", "src/a.rs", "rust_function"),
            node("test", "tests/a.rs", "test_case"),
        ] {
            g.nodes.insert(n.id.clone(), n);
        }
        g.edges.push(edge("e1", "code", "test", certainty));
        g
    }

    #[test]
    fn requirement_ids_are_short_uppercase_prefix_plus_digits() {
        for ok in ["R01", "REQ-12", "FR_3", "R1: login works"] {
            assert!(is_requirement_id(ok), "{ok} should be a requirement id");
        }
        for bad in ["", "r01", "R", "01", "TOOLONGX-1", "R1a", "R-", "login R1"] {
            assert!(
                !is_requirement_id(bad),
                "{bad} must not be a requirement id"
            );
        }
    }

    #[test]
    fn rules_parse_accepts_valid_and_rejects_unsafe_input() {
        let ok = r#"{"layering":[{"name":"ui-no-db","from_prefix":"ui/","forbidden_prefix":"db/"}],
                     "sensitive_prefixes":["auth/"]}"#;
        let r = Rules::parse(ok).unwrap();
        assert_eq!(r.layering.len(), 1);
        assert_eq!(r.sensitive_prefixes, vec!["auth/"]);

        assert!(Rules::parse(r#"{"unknown":1}"#).is_err(), "unknown fields");
        assert!(Rules::parse("not json").is_err());
        assert!(Rules::parse(r#"{"sensitive_prefixes":["../etc"]}"#).is_err());
        assert!(Rules::parse(r#"{"sensitive_prefixes":["/abs"]}"#).is_err());
        assert!(Rules::parse(r#"{"sensitive_prefixes":[""]}"#).is_err());
        assert!(Rules::parse(
            r#"{"layering":[{"name":"","from_prefix":"a","forbidden_prefix":"b"}]}"#
        )
        .is_err());
        assert!(
            Rules::parse(&" ".repeat(64 * 1024 + 1)).is_err(),
            "oversize"
        );
    }

    #[test]
    fn a_fact_linked_test_is_selected_without_a_full_suite_fallback() {
        let sel = select_tests(&linked("fact"), &["src/a.rs".to_string()], false);
        assert!(
            !sel.fallback_full_suite,
            "reasons: {:?}",
            sel.fallback_reasons
        );
        assert_eq!(sel.candidates.len(), 1);
        assert_eq!(sel.candidates[0].test_node_id, "test");
        assert_eq!(sel.candidates[0].certainty, "fact");
        assert_eq!(sel.candidates[0].edge_ids, vec!["e1"]);
    }

    #[test]
    fn an_inferred_link_is_only_a_candidate() {
        let sel = select_tests(&linked("inferred"), &["src/a.rs".to_string()], false);
        assert_eq!(sel.candidates.len(), 1);
        assert_eq!(sel.candidates[0].certainty, "candidate");
    }

    #[test]
    fn uncertain_coverage_falls_back_to_the_full_suite() {
        let g = linked("fact");
        // unindexed path
        let sel = select_tests(&g, &["src/unknown.rs".to_string()], false);
        assert!(sel.fallback_full_suite);
        assert_eq!(sel.unindexed_paths, vec!["src/unknown.rs"]);
        // no changed paths supplied
        assert!(select_tests(&g, &[], false).fallback_full_suite);
        // stale index, even though a test is linked
        assert!(select_tests(&g, &["src/a.rs".to_string()], true).fallback_full_suite);
        // an indexed change with no linked test
        let mut lone = Graph::default();
        let n = node("code", "src/a.rs", "rust_function");
        lone.nodes.insert(n.id.clone(), n);
        assert!(select_tests(&lone, &["src/a.rs".to_string()], false).fallback_full_suite);
    }

    #[test]
    fn a_truncated_graph_never_claims_confident_selection() {
        let mut g = linked("fact");
        g.truncated = true;
        assert!(select_tests(&g, &["src/a.rs".to_string()], false).fallback_full_suite);
    }
}
