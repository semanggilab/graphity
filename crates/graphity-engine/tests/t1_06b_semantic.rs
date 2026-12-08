//! T1.06.B / V06 — black-box verification of the semantic adapter.
//!
//! Acceptance (R06): "Mock provider returns validated concepts; no graph.json;
//! cache hit no call". Provider replies are fixture files; no model, network or
//! Graphify is involved (Graphify is unaudited, see the audit gap note).

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use graphity_engine::command_provider::CommandProvider;
use graphity_engine::ingest::{ingest_semantic, ingest_structural, IngestOptions};
use graphity_engine::semantic_adapter::{
    Policy, ProviderError, SemanticAdapter, SemanticError, SemanticProvider, SemanticRequest,
};
use graphity_store::Store;

const S: &str = "11111111-1111-4111-8111-111111111111";

fn sem(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/graphity_t1/semantic")
            .join(name),
    )
    .unwrap()
}

/// Returns a fixture file verbatim and counts calls.
struct FileReply {
    reply: String,
    external: bool,
    calls: Cell<usize>,
}
impl FileReply {
    fn new(name: &str) -> Self {
        Self {
            reply: sem(name),
            external: false,
            calls: Cell::new(0),
        }
    }
}
impl SemanticProvider for &FileReply {
    fn id(&self) -> &str {
        "fixture"
    }
    fn model(&self) -> &str {
        "fixture-1"
    }
    fn is_external(&self) -> bool {
        self.external
    }
    fn complete(&self, _p: &str, _t: Duration) -> Result<String, ProviderError> {
        self.calls.set(self.calls.get() + 1);
        Ok(self.reply.clone())
    }
}

fn req<'a>(text: &'a str, ctx: &'a str) -> SemanticRequest<'a> {
    SemanticRequest {
        source_id: S,
        relative_path: "doc.md",
        anchor: "ledger",
        text,
        context_fingerprint: ctx,
    }
}

fn doc_text() -> String {
    sem("doc.md")
}

fn workspace(name: &str) -> (tempfile::TempDir, tempfile::TempDir, Store) {
    let (db, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(root.path().join("doc.md"), sem(name)).unwrap();
    let mut s = Store::open(db.path().join("g.sqlite")).unwrap();
    s.migrate().unwrap();
    (db, root, s)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn q(s: &Store, sql: &str) -> Vec<String> {
    let mut st = s.connection().prepare(sql).unwrap();
    let n = st.column_count();
    let v: Vec<String> = st
        .query_map([], |r| {
            Ok((0..n)
                .map(|i| match r.get_ref(i).unwrap() {
                    rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                    v => format!("{v:?}"),
                })
                .collect::<Vec<_>>()
                .join("|"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    v
}

#[test]
fn mock_provider_returns_validated_grounded_concepts() {
    let p = FileReply::new("ok.json");
    let text = doc_text();
    let a = SemanticAdapter::new(&p, Policy::new("ws"))
        .analyze(&req(&text, "c"))
        .unwrap();
    let names: Vec<&str> = a.concepts.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Ledger", "Billing API"]);
    assert_eq!(a.rejected, 0);
    assert_eq!(
        a.concepts[0].relations,
        [("depends_on".to_string(), "Billing API".to_string())]
    );
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for c in &a.concepts {
        assert!(
            flat.contains(&c.quote),
            "every concept is grounded in the source text"
        );
    }
}

#[test]
fn hostile_or_malformed_replies_are_rejected_not_trusted() {
    let text = doc_text();
    let a = SemanticAdapter::new(&FileReply::new("ungrounded.json"), Policy::new("ws"))
        .analyze(&req(&text, "c"))
        .unwrap();
    assert_eq!(a.concepts.len(), 1, "only the grounded concept survives");
    assert_eq!(a.concepts[0].name, "Ledger");
    assert_eq!(
        a.rejected, 2,
        "'Pwned' (injected text) and 'Ghost' are dropped"
    );
    for bad in ["unknown_field.json", "malformed.txt"] {
        let p = FileReply::new(bad);
        let mut ad = SemanticAdapter::new(&p, Policy::new("ws"));
        assert!(
            matches!(
                ad.analyze(&req(&text, "c")),
                Err(SemanticError::Malformed(_))
            ),
            "{bad}"
        );
        assert!(ad.analyze(&req(&text, "c")).is_err());
        assert_eq!(p.calls.get(), 2, "{bad}: failures are never cached");
    }
}

#[test]
fn cache_hit_makes_no_call_and_policy_inputs_change_the_key() {
    let p = FileReply::new("ok.json");
    let text = doc_text();
    let mut ad = SemanticAdapter::new(&p, Policy::new("ws"));
    ad.analyze(&req(&text, "c")).unwrap();
    assert!(ad.analyze(&req(&text, "c")).unwrap().cache_hit);
    assert_eq!(p.calls.get(), 1);
    ad.analyze(&req(&text, "other-context")).unwrap();
    ad.analyze(&req(&format!("{text}\nMore."), "c")).unwrap();
    assert_eq!(p.calls.get(), 3, "context and content changes miss");
    let key = |ws: &str, ext: bool| {
        let mut pol = Policy::new(ws);
        pol.allow_external = ext;
        SemanticAdapter::new(&p, pol).cache_key(&req(&text, "c"))
    };
    assert_ne!(
        key("ws", false),
        key("other-workspace", false),
        "never shared across workspaces"
    );
    assert_ne!(
        key("ws", false),
        key("ws", true),
        "egress policy is part of the key"
    );
    assert_eq!(key("ws", false), key("ws", false), "deterministic");
}

#[test]
fn external_providers_are_denied_by_default_and_budgets_hold() {
    let text = doc_text();
    let mut ext = FileReply::new("ok.json");
    ext.external = true;
    let err = SemanticAdapter::new(&ext, Policy::new("ws"))
        .analyze(&req(&text, "c"))
        .unwrap_err();
    assert_eq!(err, SemanticError::ExternalDenied);
    assert_eq!(ext.calls.get(), 0, "no content left the process");
    let mut allow = Policy::new("ws");
    allow.allow_external = true;
    assert!(SemanticAdapter::new(&ext, allow)
        .analyze(&req(&text, "c"))
        .is_ok());

    let p = FileReply::new("ok.json");
    let mut tiny = Policy::new("ws");
    tiny.max_input_bytes = 8;
    assert!(matches!(
        SemanticAdapter::new(&p, tiny).analyze(&req(&text, "c")),
        Err(SemanticError::InputTooLarge { .. })
    ));
    let mut one = Policy::new("ws");
    one.max_calls = 1;
    let mut ad = SemanticAdapter::new(&p, one);
    ad.analyze(&req(&text, "a")).unwrap();
    assert_eq!(
        ad.analyze(&req(&text, "b")),
        Err(SemanticError::BudgetExhausted(1))
    );
    assert_eq!(p.calls.get(), 1);
}

#[cfg(unix)]
#[test]
fn bounded_worker_enforces_timeout_cap_and_clean_environment() {
    let text = doc_text();
    let worker = |script: &str| CommandProvider {
        id: "w".into(),
        model: "m".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        external: false,
        max_output_bytes: 4096,
        network: false,
        write_roots: Vec::new(),
    };
    let mut pol = Policy::new("ws");
    pol.timeout = Duration::from_millis(300);
    let t = std::time::Instant::now();
    let r = SemanticAdapter::new(worker("sleep 30"), pol).analyze(&req(&text, "c"));
    assert!(matches!(r, Err(SemanticError::Provider(_))));
    assert!(
        t.elapsed() < Duration::from_secs(10),
        "a hung worker is killed"
    );
    // a worker may not read secrets from the parent environment
    std::env::set_var("T106B_SECRET", "topsecret");
    let ok = r#"cat >/dev/null; echo "{\"concepts\":[{\"name\":\"${T106B_SECRET:-none}\",\"quote\":\"The Ledger service stores invoices.\"}]}""#;
    let a = SemanticAdapter::new(worker(ok), Policy::new("ws"))
        .analyze(&req(&text, "c"))
        .unwrap();
    assert_eq!(a.concepts[0].name, "none");
}

#[test]
fn ingest_emits_candidates_with_evidence_and_never_a_graph_json() {
    let (db, root, mut s) = workspace("doc.md");
    let p = FileReply::new("ok.json");
    let mut ad = SemanticAdapter::new(&p, Policy::new("ws"));
    let rep = ingest_semantic(
        &mut s,
        S,
        root.path(),
        &IngestOptions::default(),
        &mut ad,
        "ctx",
    )
    .unwrap();
    assert_eq!(rep.model_calls, 1);
    // concepts exist only as candidate/proposed, never as fact/confirmed
    let concept_nodes = q(&s, "SELECT id FROM nodes WHERE kind='concept'");
    assert_eq!(concept_nodes.len(), 2, "{concept_nodes:?}");
    let sem_edges = q(
        &s,
        "SELECT certainty || '|' || status FROM edge_assertions WHERE indexer='semantic_adapter'",
    );
    assert!(!sem_edges.is_empty());
    assert!(
        sem_edges.iter().all(|e| e == "candidate|proposed"),
        "{sem_edges:?}"
    );
    // evidence quotes are verbatim source text
    let src = doc_text();
    let quotes = q(
        &s,
        "SELECT snippet FROM evidence WHERE artifact_id LIKE '%concept::%'",
    );
    assert_eq!(quotes.len(), 2, "one evidence quote per concept");
    for row in quotes {
        assert!(src.replace('\n', " ").contains(&row), "{row}");
    }
    // no graph.json anywhere (repo root or graph directory)
    let mut files = Vec::new();
    walk(root.path(), &mut files);
    walk(db.path(), &mut files);
    assert!(
        !files.iter().any(|f| f
            .file_name()
            .is_some_and(|n| n.to_string_lossy().contains("graph.json"))),
        "{files:?}"
    );
    assert!(
        files.iter().filter(|f| f.starts_with(root.path())).count() == 1,
        "indexing wrote nothing into the source repository"
    );
}

#[test]
fn rerun_and_restart_make_no_calls_and_semantic_layer_is_purely_additive() {
    let (_db, root, mut s) = workspace("doc.md");
    let p = FileReply::new("ok.json");
    let o = IngestOptions::default();
    ingest_semantic(
        &mut s,
        S,
        root.path(),
        &o,
        &mut SemanticAdapter::new(&p, Policy::new("ws")),
        "ctx",
    )
    .unwrap();
    assert_eq!(p.calls.get(), 1);
    // unchanged -> the file is not even extracted
    let again = ingest_semantic(
        &mut s,
        S,
        root.path(),
        &o,
        &mut SemanticAdapter::new(&p, Policy::new("ws")),
        "ctx",
    )
    .unwrap();
    assert!(again.index.extracted.is_empty());
    assert_eq!(p.calls.get(), 1);
    // whitespace-only edit: re-extracted structurally, but no model call
    std::fs::write(root.path().join("doc.md"), format!("{}\n\n", doc_text())).unwrap();
    let ws = ingest_semantic(
        &mut s,
        S,
        root.path(),
        &o,
        &mut SemanticAdapter::new(&p, Policy::new("ws")),
        "ctx",
    )
    .unwrap();
    assert_eq!(ws.index.extracted, ["doc.md"]);
    assert_eq!(ws.model_calls, 0);
    assert_eq!(
        p.calls.get(),
        1,
        "fresh adapter + persisted cache/state: still no call"
    );
    // additive: structural rows are identical with or without the semantic pass
    let structural = |s: &Store| {
        q(s, "SELECT id, kind, path, name, start_line, end_line FROM nodes WHERE kind IN ('file','doc_section') ORDER BY id")
    };
    let db2 = tempfile::tempdir().unwrap();
    let mut s2 = Store::open(db2.path().join("g.sqlite")).unwrap();
    s2.migrate().unwrap();
    ingest_structural(&mut s2, S, root.path(), &o).unwrap();
    assert_eq!(structural(&s), structural(&s2));
}

#[test]
fn a_different_workspace_cannot_reuse_private_cache_entries() {
    let (_d1, root, mut s1) = workspace("doc.md");
    let p = FileReply::new("ok.json");
    let o = IngestOptions::default();
    ingest_semantic(
        &mut s1,
        S,
        root.path(),
        &o,
        &mut SemanticAdapter::new(&p, Policy::new("ws-one")),
        "ctx",
    )
    .unwrap();
    assert_eq!(p.calls.get(), 1);
    // even if the persisted entries are loaded into another workspace's adapter, keys differ
    let mut other = SemanticAdapter::new(&p, Policy::new("ws-two"));
    other.import_cache(s1.cache_load(100).unwrap());
    let text = doc_text();
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    other.analyze(&req(&flat, "ctx")).unwrap();
    assert_eq!(
        p.calls.get(),
        2,
        "workspace id is part of the key: no cross-workspace hit"
    );
}
