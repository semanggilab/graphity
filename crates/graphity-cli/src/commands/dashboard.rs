//! `graphity dashboard` — one-shot self-contained HTML management panel.
//!
//! Aggregates the full analysis surface (overview, business modules, feature
//! clusters, checks, dead code, questions, purity) into a single offline HTML
//! file with zero external resources. Each section is computed independently
//! and degrades to an `{"error": …}` payload, so one failing analysis never
//! blanks the whole panel.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use graphity_engine::business_pack::{propose_business_pack, BusinessPackOptions};
use graphity_engine::checks::{run_checks, CheckOptions};
use graphity_engine::config::{storage_path_for_repo, DEFAULT_STORAGE_DIR};
use graphity_engine::dead_code::{analyze_dead_code, DeadCodeOptions};
use graphity_engine::feature_map::{analyze_feature_map, FeatureMapOptions};
use graphity_engine::questions::{analyze_questions, QuestionsOptions};
use graphity_engine::symbol_facts::{analyze_symbol_facts, Purity, SymbolFactsOptions};
use graphity_core::{EdgeAssertion, Node, NodeKind};
use graphity_store::Store;
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct DashboardRunArgs {
    pub repo_root: PathBuf,
    pub out: Option<PathBuf>,
    /// Render a workspace graph (`~/.graphity/`) instead of the repo index.
    pub workspace: Option<String>,
    /// Restrict a workspace dashboard to one registered source.
    pub source: Option<String>,
    pub registry: Option<PathBuf>,
}

pub fn run(args: DashboardRunArgs) -> Result<()> {
    let repo_root = &args.repo_root;
    let data = match &args.workspace {
        Some(ws) => collect_workspace(ws, args.source.as_deref(), args.registry.as_deref())?,
        None => collect(repo_root),
    };
    if args.workspace.is_some() && args.out.is_none() {
        anyhow::bail!("--workspace needs an explicit --out FILE (workspace data never writes into a repository)");
    }
    let html = render_dashboard_html(&serde_json::to_string(&data).context("serialising data")?);
    let target = match &args.out {
        Some(p) => p.clone(),
        None => repo_root
            .join(DEFAULT_STORAGE_DIR)
            .join("export/dashboard.html"),
    };
    super::output::write_atomic(&target, &html)
        .with_context(|| format!("writing dashboard to {}", target.display()))?;
    eprintln!("wrote {}", target.display());
    eprintln!("open it in any browser — fully offline, no server required.");
    Ok(())
}

/// Run one analysis section, folding errors into a JSON payload instead of
/// aborting the panel. Error chains may carry absolute host paths (store
/// open contexts, IO errors); redact them so a shared dashboard never
/// leaks the host directory layout (issues2.md #40).
fn section<T: serde::Serialize>(repo_root: &Path, result: Result<T>) -> Value {
    match result {
        Ok(v) => serde_json::to_value(v).unwrap_or_else(|e| json!({ "error": e.to_string() })),
        Err(e) => {
            let mut msg = format!("{e:#}");
            let root = repo_root.to_string_lossy();
            if !root.is_empty() {
                msg = msg.replace(root.as_ref(), "<repo>");
            }
            json!({ "error": msg })
        }
    }
}

fn collect(repo_root: &Path) -> Value {
    let overview = section(repo_root, overview(repo_root));
    let modules = section(
        repo_root,
        propose_business_pack(BusinessPackOptions {
            repo_root: repo_root.to_path_buf(),
            ..BusinessPackOptions::default()
        })
        .context("propose"),
    );
    let features = section(
        repo_root,
        analyze_feature_map(FeatureMapOptions {
            repo_root: repo_root.to_path_buf(),
            ..FeatureMapOptions::default()
        })
        .context("features"),
    );
    let checks = section(
        repo_root,
        run_checks(CheckOptions {
            repo_root: repo_root.to_path_buf(),
            impact: None,
        })
        .context("check"),
    );
    let dead_code = section(
        repo_root,
        analyze_dead_code(DeadCodeOptions {
            repo_root: repo_root.to_path_buf(),
            ..DeadCodeOptions::default()
        })
        .context("dead-code"),
    );
    let questions = section(
        repo_root,
        analyze_questions(QuestionsOptions {
            repo_root: repo_root.to_path_buf(),
            ..QuestionsOptions::default()
        })
        .context("questions"),
    );
    let purity = section(repo_root, purity_summary(repo_root));
    let documentation = section(repo_root, documentation_summary(repo_root));

    // Repo *name* only — dashboards travel (CI artifacts, pasted into
    // issues), and the absolute path would leak usernames and host
    // directory layout (issues2.md #40).
    let repo_name = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "repository".to_string());
    json!({
        "meta": {
            "repo": repo_name,
            "generated_at": chrono_lite_now(),
            "tool": format!("graphity {}", env!("CARGO_PKG_VERSION")),
        },
        "overview": overview,
        "modules": modules,
        "features": features,
        "checks": checks,
        "dead_code": dead_code,
        "questions": questions,
        "purity": purity,
        "documentation": documentation,
    })
}

const UNSUPPORTED_IN_WORKSPACE: &str = "Not available for workspace graphs: this analysis reads a repository index (run `graphity index` in a repository). Documentation views are shown below.";

/// Dashboard for a workspace graph. Code analyses need a repository index, so
/// they report why they are unavailable; overview and documentation views are
/// computed straight from the workspace store, optionally for one source.
fn collect_workspace(
    workspace: &str,
    source: Option<&str>,
    registry_path: Option<&Path>,
) -> Result<Value> {
    use graphity_store::registry::Registry;
    let reg_path = match registry_path {
        Some(p) => p.to_path_buf(),
        None => super::ingest::default_registry()?,
    };
    let registry = Registry::open(&reg_path).context("opening registry")?;
    let ws = registry.resolve_workspace(workspace)?;
    let prefix = match source {
        Some(s) => Some(format!("{}::", registry.resolve_source(&ws.id, s)?.id)),
        None => None,
    };
    let store = Store::open_read_only(registry.workspace_db_path_checked(&ws)?)
        .context("opening workspace graph")?;
    let nodes: Vec<_> = store
        .list_all_nodes()
        .context("listing nodes")?
        .into_iter()
        .filter(|n| prefix.as_ref().is_none_or(|p| n.id.as_str().starts_with(p)))
        .collect();
    let edges: Vec<_> = store
        .list_all_edges()
        .context("listing edges")?
        .into_iter()
        .filter(|e| prefix.as_ref().is_none_or(|p| e.from_id.as_str().starts_with(p) && e.to_id.as_str().starts_with(p)))
        .collect();
    let names: std::collections::BTreeMap<String, String> = registry
        .list_sources(&ws.id, None)?
        .into_iter()
        .map(|s| (s.id, s.slug))
        .collect();
    let unsupported = || json!({ "error": UNSUPPORTED_IN_WORKSPACE });
    Ok(json!({
        "meta": {
            "repo": format!("workspace {}{}", ws.slug, source.map(|s| format!(" / {s}")).unwrap_or_default()),
            "generated_at": chrono_lite_now(),
            "tool": format!("graphity {}", env!("CARGO_PKG_VERSION")),
        },
        "overview": overview_of(&nodes, &edges),
        "modules": unsupported(),
        "features": unsupported(),
        "checks": unsupported(),
        "dead_code": unsupported(),
        "questions": unsupported(),
        "purity": unsupported(),
        "documentation": documentation_of(&nodes, &edges, Some(&names)),
    }))
}

fn is_doc_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::DocSection
            | NodeKind::Requirement
            | NodeKind::AcceptanceCriterion
            | NodeKind::Adr
            | NodeKind::Concept
    )
}

/// Documentation view of the graph, independent of any programming language:
/// per-document inventory, modules (source + directory), unreferenced
/// documentation and requirements/criteria with no implementation or test
/// link. Missing links are reported as questions, never as proof of absence.
fn documentation_of(
    nodes: &[Node],
    edges: &[EdgeAssertion],
    source_names: Option<&std::collections::BTreeMap<String, String>>,
) -> Value {
    use std::collections::{BTreeMap, BTreeSet};
    let doc_ids: BTreeSet<&str> = nodes
        .iter()
        .filter(|n| is_doc_kind(n.kind))
        .map(|n| n.id.as_str())
        .collect();
    let mut inbound: BTreeSet<&str> = BTreeSet::new();
    let mut linked_out: BTreeSet<&str> = BTreeSet::new();
    let mut linked_any: BTreeMap<&str, usize> = BTreeMap::new();
    for e in edges {
        if e.kind.as_str() == "contains" {
            continue;
        }
        inbound.insert(e.to_id.as_str());
        let (f, t) = (e.from_id.as_str(), e.to_id.as_str());
        if doc_ids.contains(f) && !doc_ids.contains(t) {
            linked_out.insert(f);
            *linked_any.entry(f).or_default() += 1;
        }
        if doc_ids.contains(t) && !doc_ids.contains(f) {
            linked_out.insert(t);
            *linked_any.entry(t).or_default() += 1;
        }
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    #[derive(Default)]
    struct Group {
        sections: usize,
        requirements: usize,
        criteria: usize,
        adrs: usize,
        concepts: usize,
        linked_code: usize,
        unreferenced: usize,
    }
    let mut docs: BTreeMap<(String, String), Group> = BTreeMap::new();
    let mut orphans = Vec::new();
    let mut questions = Vec::new();
    for n in nodes.iter().filter(|n| is_doc_kind(n.kind)) {
        *counts.entry(n.kind.as_str()).or_default() += 1;
        let id = n.id.as_str();
        // Only workspace graphs namespace ids by source; repo ids start with
        // a node-kind prefix that is not a source.
        let source = source_names.map_or(String::new(), |names| {
            let raw = id.split_once("::").map_or("", |(s, _)| s);
            names.get(raw).cloned().unwrap_or_else(|| raw.to_string())
        });
        let path = n.path.clone().unwrap_or_default();
        let g = docs.entry((source, path.clone())).or_default();
        match n.kind {
            NodeKind::DocSection => g.sections += 1,
            NodeKind::Requirement => g.requirements += 1,
            NodeKind::AcceptanceCriterion => g.criteria += 1,
            NodeKind::Adr => g.adrs += 1,
            _ => g.concepts += 1,
        }
        g.linked_code += linked_any.get(id).copied().unwrap_or(0);
        if !inbound.contains(id) && n.kind != NodeKind::Concept {
            g.unreferenced += 1;
            if orphans.len() < 500 {
                orphans.push(json!({"id": id, "kind": n.kind.as_str(), "name": n.name, "path": n.path}));
            }
        }
        let needs_link = matches!(n.kind, NodeKind::Requirement | NodeKind::AcceptanceCriterion);
        if needs_link && !linked_out.contains(id) && questions.len() < 500 {
            let what = if n.kind == NodeKind::Requirement { "implementation or test" } else { "verification" };
            questions.push(json!({
                "category": "unlinked_requirement",
                "prompt": format!("`{}` has no {what} link to code or tests. Is it implemented elsewhere, not yet built, or missing a declared link?", n.name.clone().unwrap_or_else(|| id.to_string())),
                "artifact_id": id,
                "path": n.path,
            }));
        }
    }
    let documents: Vec<Value> = docs
        .iter()
        .map(|((source, path), g)| json!({
            "source": source, "path": path, "sections": g.sections, "requirements": g.requirements,
            "criteria": g.criteria, "adrs": g.adrs, "concepts": g.concepts,
            "linked_code": g.linked_code, "unreferenced": g.unreferenced,
        }))
        .collect();
    json!({
        "counts": counts,
        "documents": documents,
        "orphans": orphans,
        "questions": questions,
        "unlinked_requirements": questions.len(),
    })
}

fn documentation_summary(repo_root: &Path) -> Result<Value> {
    let db = storage_path_for_repo(repo_root)?;
    let store =
        Store::open(&db).with_context(|| format!("opening graph store at {}", db.display()))?;
    let nodes = store.list_all_nodes().context("listing nodes")?;
    let edges = store.list_all_edges().context("listing edges")?;
    Ok(documentation_of(&nodes, &edges, None))
}

/// Node / edge counts by kind straight from the store.
fn overview(repo_root: &Path) -> Result<Value> {
    let db = storage_path_for_repo(repo_root)?;
    let store =
        Store::open(&db).with_context(|| format!("opening graph store at {}", db.display()))?;
    let nodes = store.list_all_nodes().context("listing nodes")?;
    let edges = store.list_all_edges().context("listing edges")?;
    Ok(overview_of(&nodes, &edges))
}

fn overview_of(nodes: &[Node], edges: &[EdgeAssertion]) -> Value {
    let mut node_kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for n in nodes {
        *node_kinds.entry(n.kind.as_str().to_string()).or_default() += 1;
    }
    let mut edge_kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for e in edges {
        *edge_kinds.entry(e.kind.as_str().to_string()).or_default() += 1;
    }
    json!({
        "nodes": nodes.len(),
        "edges": edges.len(),
        "node_kinds": node_kinds,
        "edge_kinds": edge_kinds,
    })
}

/// Purity counts plus a bounded sample of impure symbols (full facts would
/// dominate the payload on large repos).
fn purity_summary(repo_root: &Path) -> Result<Value> {
    let report = analyze_symbol_facts(SymbolFactsOptions {
        repo_root: repo_root.to_path_buf(),
        max_symbols: 0,
        ..SymbolFactsOptions::default()
    })
    .context("purity")?;
    let impure_sample: Vec<Value> = report
        .facts
        .iter()
        .filter(|f| f.purity == Purity::Impure)
        .take(100)
        .map(|f| {
            json!({
                "name": f.name,
                "path": f.path,
                "signals": f.impurity_signals,
            })
        })
        .collect();
    Ok(json!({
        "stats": report.stats,
        "impure_sample": impure_sample,
    }))
}

/// RFC3339-ish local timestamp without pulling a chrono dependency.
fn chrono_lite_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix:{secs}")
}

/// Inline the data into the panel template. Any `</` inside the JSON is
/// escaped to `<\/` (a valid JSON escape) so the payload can never close the
/// host `<script>` tag early.
fn render_dashboard_html(data_json: &str) -> String {
    let safe = data_json.replace("</", "<\\/");
    DASHBOARD_TEMPLATE.replacen(
        "/*SS_DASHBOARD_DATA*/",
        &format!("window.__SS_DASHBOARD__ = {safe};"),
        1,
    )
}

const DASHBOARD_TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Graphity Dashboard</title>
<style>
:root{--bg:#0f1115;--panel:#171a21;--panel2:#1d212b;--text:#e6e9f0;--muted:#8b93a7;--accent:#5b8cff;--ok:#3fb96f;--warn:#e0a93e;--err:#e05c5c;--border:#262b38}
*{box-sizing:border-box;margin:0;padding:0}
body{background:var(--bg);color:var(--text);font:14px/1.55 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,"PingFang SC","Microsoft YaHei",sans-serif}
.layout{display:flex;min-height:100vh}
nav{width:208px;background:var(--panel);border-right:1px solid var(--border);padding:18px 0;position:sticky;top:0;height:100vh}
nav h1{font-size:16px;padding:0 18px 14px;color:var(--accent);letter-spacing:.4px}
nav button{display:block;width:100%;text-align:left;padding:9px 18px;background:none;border:0;color:var(--muted);font-size:14px;cursor:pointer;border-left:3px solid transparent}
nav button:hover{color:var(--text)}
nav button.active{color:var(--text);border-left-color:var(--accent);background:var(--panel2)}
nav .meta{padding:14px 18px;font-size:11px;color:var(--muted);border-top:1px solid var(--border);margin-top:14px;word-break:break-all}
main{flex:1;padding:22px 26px;max-width:1280px}
h2{font-size:18px;margin-bottom:14px}
.cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(170px,1fr));gap:12px;margin-bottom:18px}
.card{background:var(--panel);border:1px solid var(--border);border-radius:10px;padding:14px}
.card .v{font-size:24px;font-weight:600}
.card .k{color:var(--muted);font-size:12px;margin-top:2px}
table{width:100%;border-collapse:collapse;background:var(--panel);border:1px solid var(--border);border-radius:10px;overflow:hidden}
th,td{padding:8px 12px;text-align:left;border-bottom:1px solid var(--border);vertical-align:top}
th{background:var(--panel2);color:var(--muted);font-weight:500;font-size:12px;text-transform:uppercase;letter-spacing:.5px}
tr:last-child td{border-bottom:0}
td.num{text-align:right;font-variant-numeric:tabular-nums}
.tag{display:inline-block;padding:1px 8px;border-radius:99px;font-size:11px;border:1px solid var(--border);color:var(--muted);margin:1px 2px 1px 0}
.tag.ok{color:var(--ok);border-color:var(--ok)}
.tag.warn{color:var(--warn);border-color:var(--warn)}
.tag.err{color:var(--err);border-color:var(--err)}
.muted{color:var(--muted)}
.search{width:100%;max-width:420px;background:var(--panel);border:1px solid var(--border);color:var(--text);border-radius:8px;padding:8px 12px;margin-bottom:14px;font-size:13px}
.search:focus{outline:none;border-color:var(--accent)}
.empty{color:var(--muted);padding:26px;text-align:center;background:var(--panel);border:1px dashed var(--border);border-radius:10px}
.bar{height:8px;border-radius:4px;background:var(--panel2);overflow:hidden;min-width:80px}
.bar i{display:block;height:100%;background:var(--accent)}
code{background:var(--panel2);border-radius:4px;padding:1px 5px;font-size:12px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace}
section{display:none}section.show{display:block}
.hint{font-size:12px;color:var(--muted);margin:10px 0 16px}
</style>
</head>
<body>
<script>/*SS_DASHBOARD_DATA*/</script>
<div class="layout">
<nav>
  <h1>Graphity</h1>
  <button data-t="overview" class="active">overview</button>
  <button data-t="modules">business modules</button>
  <button data-t="features">feature clusters</button>
  <button data-t="checks">checks</button>
  <button data-t="dead">dead code</button>
  <button data-t="questions">open questions</button>
  <button data-t="purity">purity</button>
  <div class="meta" id="meta"></div>
</nav>
<main>
  <section id="t-overview" class="show"></section>
  <section id="t-modules"></section>
  <section id="t-features"></section>
  <section id="t-checks"></section>
  <section id="t-dead"></section>
  <section id="t-questions"></section>
  <section id="t-purity"></section>
</main>
</div>
<script>
(function(){
"use strict";
var D = window.__SS_DASHBOARD__ || {};
function esc(s){return String(s==null?"":s).replace(/[&<>"]/g,function(c){return{"&":"&amp;","<":"&lt;",">":"&gt;","\"":"&quot;"}[c];});}
function el(id){return document.getElementById(id);}
function card(v,k){return '<div class="card"><div class="v">'+esc(v)+'</div><div class="k">'+esc(k)+'</div></div>';}
function err(sec){return sec&&sec.error?'<div class="empty">analysis failed: '+esc(sec.error)+'</div>':null;}
function empty(msg){return '<div class="empty">'+esc(msg)+'</div>';}
function table(headers,rows){
  if(!rows.length)return empty("(no data)");
  var h='<table><thead><tr>'+headers.map(function(x){return '<th>'+esc(x)+'</th>';}).join("")+'</tr></thead><tbody>';
  h+=rows.map(function(r){return '<tr>'+r.map(function(c){return '<td>'+c+'</td>';}).join("")+'</tr>';}).join("");
  return h+'</tbody></table>';
}
function searchable(containerId,inputPh,renderRows){
  var box='<input class="search" placeholder="'+esc(inputPh)+'" id="'+containerId+'-q"><div id="'+containerId+'-body"></div>';
  return {html:box,bind:function(){
    var q=el(containerId+'-q'),body=el(containerId+'-body');
    var update=function(){body.innerHTML=renderRows((q.value||"").toLowerCase());};
    q.addEventListener('input',update);update();
  }};
}

// ---- meta ----
var meta=D.meta||{};
el('meta').innerHTML='repo: '+esc(meta.repo||'?')+'<br>'+esc(meta.tool||'')+'<br>'+esc(meta.generated_at||'');

// ---- overview ----
(function(){
  var s=el('t-overview'); var o=D.overview||{};
  var e=err(o); if(e){s.innerHTML='<h2>Overview</h2>'+e;return;}
  var checks=D.checks&&D.checks.findings?D.checks.findings.length:0;
  var dead=D.dead_code&&D.dead_code.stats?D.dead_code.stats.candidates||((D.dead_code.candidates||[]).length):((D.dead_code||{}).candidates||[]).length;
  var qs=D.questions&&D.questions.questions?D.questions.questions.length:0;
  var html='<h2>Overview</h2><div class="cards">'
    +card(o.nodes||0,'graph nodes')+card(o.edges||0,'graph edges')
    +card((D.modules&&D.modules.modules||[]).length,'business modules')
    +card((D.features&&D.features.clusters||[]).length,'feature clusters')
    +card(checks,'check findings')+card(dead,'dead-code candidates')+card(qs,'open questions')
    +'</div>';
  var nk=o.node_kinds||{},ek=o.edge_kinds||{};
  var nkRows=Object.keys(nk).sort(function(a,b){return nk[b]-nk[a];}).slice(0,18).map(function(k){return [esc(k),'<span class="num">'+nk[k]+'</span>'];});
  var ekRows=Object.keys(ek).sort(function(a,b){return ek[b]-ek[a];}).map(function(k){return [esc(k),'<span class="num">'+ek[k]+'</span>'];});
  html+='<div style="display:grid;grid-template-columns:1fr 1fr;gap:14px"><div><h2>Node types</h2>'+table(['kind','count'],nkRows)+'</div><div><h2>Edge types</h2>'+table(['kind','count'],ekRows)+'</div></div>';
  html+='<p class="hint">For the interactive code graph use <code>graphity graph --format web</code>.</p>';
  s.innerHTML=html;
})();

// ---- modules ----
(function(){
  var s=el('t-modules'); var m=D.modules||{};
  var e=err(m); if(e){s.innerHTML='<h2>Business modules</h2>'+e;return;}
  var mods=m.modules||[];
  var sec=searchable('mods','filter by module name / path…',function(q){
    var rows=mods.filter(function(x){
      return !q||String(x.name||'').toLowerCase().indexOf(q)>=0||String(x.path_prefix||'').toLowerCase().indexOf(q)>=0;
    }).map(function(x){
      var coh=Math.round((x.cohesion||0)*100);
      return [esc(x.name)+'<br><span class="muted">'+esc(x.id)+'</span>',
        esc(x.path_prefix||''),
        '<span class="num">'+(x.file_count||0)+'</span>',
        '<span class="num">'+(x.symbol_count||0)+'</span>',
        '<span class="num">'+(x.test_count||0)+'</span>',
        '<div class="bar" title="'+coh+'%"><i style="width:'+coh+'%"></i></div>',
        (x.depends_on||[]).slice(0,6).map(function(d){return '<span class="tag">'+esc(d)+'</span>';}).join("")];
    });
    return table(['module','path','files','symbols','tests','cohesion','depends on'],rows);
  });
  s.innerHTML='<h2>Business modules ('+mods.length+')</h2>'+sec.html; sec.bind();
})();

// ---- features ----
(function(){
  var s=el('t-features'); var f=D.features||{};
  var e=err(f); if(e){s.innerHTML='<h2>Feature clusters</h2>'+e;return;}
  var cs=f.clusters||[];
  var sec=searchable('feats','filter by cluster name / path…',function(q){
    var rows=cs.filter(function(c){
      return !q||String(c.name||'').toLowerCase().indexOf(q)>=0||String(c.seed_path||'').toLowerCase().indexOf(q)>=0;
    }).map(function(c){
      return [esc(c.name),esc(c.seed_path||''),
        '<span class="num">'+(c.node_count||0)+'</span>',
        '<span class="num">'+(c.seed_score||0)+'</span>',
        (c.roles||[]).map(function(r){return '<span class="tag ok">'+esc(r)+'</span>';}).join("")||'<span class="muted">—</span>'];
    });
    return table(['cluster','seed files','nodes','seed score','framework roles'],rows);
  });
  s.innerHTML='<h2>Feature clusters ('+cs.length+')</h2>'+sec.html; sec.bind();
})();

// ---- checks ----
(function(){
  var s=el('t-checks'); var c=D.checks||{};
  var e=err(c); if(e){s.innerHTML='<h2>Checks</h2>'+e;return;}
  var fs=c.findings||[];
  var rows=fs.map(function(x){
    var sev=String(x.severity||'').toLowerCase();
    var cls=sev==='error'?'err':(sev==='warning'?'warn':'ok');
    return ['<span class="tag '+cls+'">'+esc(sev||'info')+'</span>',esc(x.code||''),esc(x.message||''),esc(x.path||'')];
  });
  s.innerHTML='<h2>Checks ('+fs.length+')</h2>'+(rows.length?table(['level','code','message','path'],rows):empty('0 findings — docs and code are currently consistent'));
})();

// ---- dead code ----
(function(){
  var s=el('t-dead'); var d=D.dead_code||{};
  var e=err(d); if(e){s.innerHTML='<h2>Dead code</h2>'+e;return;}
  var st=d.stats||{};
  var cards='<div class="cards">'+card(st.total_code_symbols||0,'total symbols')+card(st.entrypoints||0,'entry points')+card(st.reachable||0,'reachable')+card((d.candidates||[]).length,'candidates')+'</div>';
  var cs=d.candidates||[];
  var sec=searchable('dead','filter by symbol name / path…',function(q){
    var rows=cs.filter(function(x){
      return !q||String(x.label||'').toLowerCase().indexOf(q)>=0||String(x.path||'').toLowerCase().indexOf(q)>=0;
    }).slice(0,500).map(function(x){
      var conf=String(x.confidence||'').toLowerCase();
      var cls=conf==='high'?'err':(conf==='medium'?'warn':'ok');
      return ['<span class="tag '+cls+'">'+esc(conf)+'</span>',esc(x.label||''),esc(x.kind||''),esc(x.path||''),(x.reasons||[]).map(esc).join('<br>')];
    });
    return table(['confidence','symbol','kind','path','reasons'],rows);
  });
  s.innerHTML='<h2>Dead-code candidates</h2>'+cards+sec.html; sec.bind();
})();

// ---- questions ----
(function(){
  var s=el('t-questions'); var qd=D.questions||{};
  var e=err(qd); if(e){s.innerHTML='<h2>Open questions</h2>'+e;return;}
  var qs=qd.questions||[];
  var rows=qs.map(function(x){
    var sev=String(x.severity||'').toLowerCase();
    return ['<span class="tag '+(sev==='warn'?'warn':'ok')+'">'+esc(x.category||'')+'</span>',esc(x.prompt||''),esc(x.artifact_id||''),esc(x.path||'')];
  });
  s.innerHTML='<h2>Open questions ('+qs.length+')</h2>'+(rows.length?table(['category','question','artifact','path'],rows):empty('no open questions'));
})();

// ---- purity ----
(function(){
  var s=el('t-purity'); var p=D.purity||{};
  var e=err(p); if(e){s.innerHTML='<h2>Purity</h2>'+e;return;}
  var st=p.stats||{};
  var cards='<div class="cards">'+card(st.analyzed||0,'analyzed')+card(st.pure||0,'pure')+card(st.impure||0,'side effects')+card(st.unknown||0,'unknown')+'</div>';
  var rows=(p.impure_sample||[]).map(function(x){
    return [esc(x.name||''),esc(x.path||''),(x.signals||[]).map(function(g){return '<span class="tag warn">'+esc(g)+'</span>';}).join("")];
  });
  s.innerHTML='<h2>Purity</h2>'+cards+'<h2>Side-effect samples (first 100)</h2>'+table(['symbol','path','side-effect signals'],rows);
})();

// ---- documentation augmentation (kind: documentation) ----
(function(){
  var doc=D.documentation||{}; var counts=doc.counts||{};
  var total=Object.keys(counts).reduce(function(a,k){return a+counts[k];},0);
  if(!total) return;
  function add(id,html){var s=el(id); if(s) s.insertAdjacentHTML('beforeend',html);}
  var docs=doc.documents||[], orphans=doc.orphans||[], qs=doc.questions||[];
  var nDocs=docs.length;
  // overview
  add('t-overview','<h2>Documentation</h2><div class="cards">'+card(nDocs,'documents')+card(counts.doc_section||0,'sections')+card(counts.requirement||0,'requirements')+card(counts.acceptance_criterion||0,'acceptance criteria')+card(counts.adr||0,'ADRs')+card(counts.concept||0,'concepts')+'</div>');
  // business modules -> documentation modules (source + directory)
  var mods={};
  docs.forEach(function(d){
    var dir=String(d.path||'').split('/').slice(0,-1).join('/')||'.';
    var key=(d.source||'')+'|'+dir;
    var m=mods[key]||(mods[key]={source:d.source||'',dir:dir,docs:0,sections:0,requirements:0,linked:0,unref:0});
    m.docs++;m.sections+=d.sections;m.requirements+=d.requirements;m.linked+=d.linked_code;m.unref+=d.unreferenced;
  });
  var mrows=Object.keys(mods).sort().map(function(k){var m=mods[k];return [esc(m.source),esc(m.dir),String(m.docs),String(m.sections),String(m.requirements),String(m.linked),String(m.unref)];});
  add('t-modules','<h2>Documentation modules ('+mrows.length+')</h2>'+table(['source','directory','documents','sections','requirements','links to code/tests','unreferenced'],mrows));
  // checks: coverage summary
  var linkedReq=(counts.requirement||0)-qs.filter(function(q){return q.prompt.indexOf('implementation')>=0;}).length;
  add('t-checks','<h2>Documentation coverage</h2><div class="cards">'+card(counts.requirement||0,'requirements')+card(Math.max(linkedReq,0),'with implementation/test link')+card(doc.unlinked_requirements||0,'unlinked requirements/criteria')+card(orphans.length,'unreferenced doc nodes')+'</div><p class="hint">A missing link is a question, not proof that the implementation is absent.</p>');
  // dead code -> unreferenced documentation
  var orows=orphans.slice(0,500).map(function(x){return [esc(x.kind),esc(x.name||''),esc(x.path||'')];});
  add('t-dead','<h2>Unreferenced documentation ('+orphans.length+')</h2>'+(orows.length?table(['kind','name','path'],orows):empty('every documentation node is referenced')));
  // open questions
  var qrows=qs.map(function(x){return ['<span class="tag warn">'+esc(x.category)+'</span>',esc(x.prompt),esc(x.artifact_id),esc(x.path||'')];});
  add('t-questions','<h2>Documentation questions ('+qs.length+')</h2>'+(qrows.length?table(['category','question','artifact','path'],qrows):empty('no unlinked requirements')));
  // purity
  add('t-purity','<p class="hint">Purity applies to code symbols. Documentation nodes ('+total+') have no side effects to analyse, so nothing is reported for them.</p>');
})();

// ---- tabs ----
var btns=document.querySelectorAll('nav button[data-t]');
btns.forEach(function(b){
  b.addEventListener('click',function(){
    btns.forEach(function(x){x.classList.remove('active');});
    document.querySelectorAll('main section').forEach(function(x){x.classList.remove('show');});
    b.classList.add('active');
    el('t-'+b.getAttribute('data-t')).classList.add('show');
  });
});
})();
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_neutralises_script_close_in_data() {
        let html = render_dashboard_html(r#"{"x":"</script><script>alert(1)"}"#);
        assert!(!html.contains("</script><script>alert"));
        assert!(html.contains("window.__SS_DASHBOARD__"));
    }

    #[test]
    fn template_keeps_data_slot_and_offline_invariants() {
        assert!(DASHBOARD_TEMPLATE.contains("/*SS_DASHBOARD_DATA*/"));
        assert!(!DASHBOARD_TEMPLATE.contains("src=\"http"));
        assert!(!DASHBOARD_TEMPLATE.contains("href=\"http"));
    }

    /// issues2.md #40: dashboards get shared (CI artifacts, issues). The
    /// payload must identify the repo by name only — never by the host's
    /// absolute path, which leaks usernames and directory layout.
    #[test]
    fn collect_embeds_repo_name_not_host_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("acme-app");
        std::fs::create_dir_all(repo.join(".graphity")).unwrap();
        let data = collect(&repo);
        let payload = serde_json::to_string(&data).unwrap();
        assert_eq!(data["meta"]["repo"], "acme-app");
        let host_prefix = dir.path().to_string_lossy().to_string();
        assert!(
            !payload.contains(&host_prefix),
            "absolute host path must not appear in the dashboard payload"
        );
    }

    fn doc_node(id: &str, kind: NodeKind, path: &str) -> Node {
        let mut n = Node::new(graphity_core::ArtifactId::new(id.to_string()), kind);
        n.path = Some(path.to_string());
        n.name = Some(id.to_string());
        n
    }

    #[test]
    fn documentation_view_groups_documents_and_flags_unlinked_requirements() {
        let nodes = vec![
            doc_node("S1::docsec::a.md#x", NodeKind::DocSection, "docs/a.md"),
            doc_node("S1::req::R1", NodeKind::Requirement, "docs/a.md"),
            doc_node("S1::req::R2", NodeKind::Requirement, "docs/a.md"),
            doc_node("S1::fn::code", NodeKind::RustFunction, "src/lib.rs"),
        ];
        let link = graphity_core::EdgeAssertion::declared(
            graphity_core::ArtifactId::new("S1::req::R1".to_string()),
            graphity_core::ArtifactId::new("S1::fn::code".to_string()),
            graphity_core::EdgeKind::DeclaresImplementation,
            graphity_core::EdgeSource::Markdown,
        );
        let names = std::collections::BTreeMap::from([("S1".to_string(), "backend".to_string())]);
        let v = documentation_of(&nodes, &[link], Some(&names));
        assert_eq!(v["counts"]["requirement"], 2);
        assert_eq!(v["documents"][0]["source"], "backend");
        assert_eq!(v["documents"][0]["path"], "docs/a.md");
        let q = v["questions"].as_array().unwrap();
        assert_eq!(q.len(), 1, "only R2 lacks an implementation link: {q:?}");
        assert_eq!(q[0]["artifact_id"], "S1::req::R2");
        // R1 is linked outwards but nothing references it: still reported as unreferenced.
        assert!(v["orphans"].as_array().unwrap().iter().any(|o| o["id"] == "S1::req::R2"));
        assert!(documentation_of(&[], &[], None)["counts"].as_object().unwrap().is_empty());
    }

    #[test]
    fn template_exposes_every_menu_and_documentation_blocks() {
        for tab in ["overview", "modules", "features", "checks", "dead", "questions", "purity"] {
            assert!(DASHBOARD_TEMPLATE.contains(&format!("data-t=\"{tab}\"")), "{tab}");
        }
        assert!(DASHBOARD_TEMPLATE.contains("Documentation modules"));
        assert!(DASHBOARD_TEMPLATE.contains("Unreferenced documentation"));
    }
}
