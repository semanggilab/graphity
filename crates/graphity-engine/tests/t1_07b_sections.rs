//! T1.07.B / V07 — black-box verification of section-level incremental
//! extraction through the full ingest path (scan -> store -> sections).
//!
//! Acceptance (R07): "One section edit reextracts only changed/invalidated
//! sections". The provider is a frozen, deterministic stand-in: one concept per
//! sentence (quote = the sentence), so results depend only on the text and an
//! incremental run must equal a clean rebuild.

use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

use groundgraph_engine::ingest::{ingest_semantic, IngestOptions};
use groundgraph_engine::semantic_adapter::{
    Policy, ProviderError, SemanticAdapter, SemanticProvider,
};
use groundgraph_store::Store;

const S: &str = "11111111-1111-4111-8111-111111111111";

struct PerSentence<'a> {
    calls: &'a Cell<usize>,
    down: &'a Cell<bool>,
}
impl SemanticProvider for PerSentence<'_> {
    fn id(&self) -> &str {
        "per-sentence"
    }
    fn model(&self) -> &str {
        "frozen-1"
    }
    fn is_external(&self) -> bool {
        false
    }
    fn complete(&self, p: &str, _: Duration) -> Result<String, ProviderError> {
        self.calls.set(self.calls.get() + 1);
        if self.down.get() {
            return Err(ProviderError::Failed("down".into()));
        }
        let doc = p
            .split("<<<DOCUMENT\n")
            .nth(1)
            .and_then(|r| r.split("\nDOCUMENT>>>").next())
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let concepts: Vec<_> = doc
            .split_inclusive(". ")
            .map(str::trim)
            .filter(|s| s.split(' ').count() >= 2)
            .map(|s| {
                let name: Vec<&str> = s.split(' ').take(2).collect();
                serde_json::json!({"name": name.join(" "), "quote": s})
            })
            .collect();
        Ok(serde_json::json!({ "concepts": concepts }).to_string())
    }
}

fn guide() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/graphity_t1/sections/guide.md"),
    )
    .unwrap()
}

struct Rig {
    db: tempfile::TempDir,
    root: tempfile::TempDir,
    calls: Cell<usize>,
    down: Cell<bool>,
}
impl Rig {
    fn new(doc: &str) -> Self {
        let r = Self {
            db: tempfile::tempdir().unwrap(),
            root: tempfile::tempdir().unwrap(),
            calls: Cell::new(0),
            down: Cell::new(false),
        };
        r.write(doc);
        r
    }
    fn write(&self, doc: &str) {
        std::fs::write(self.root.path().join("guide.md"), doc).unwrap();
    }
    fn store(&self) -> Store {
        let mut s = Store::open(self.db.path().join("g.sqlite")).unwrap();
        s.migrate().unwrap();
        s
    }
    /// One ingest "process": fresh store handle and fresh adapter every time.
    fn run(&self, ctx: &str) -> (groundgraph_engine::ingest::IngestReport, usize) {
        let before = self.calls.get();
        let mut s = self.store();
        let mut ad = SemanticAdapter::new(
            PerSentence {
                calls: &self.calls,
                down: &self.down,
            },
            Policy::new("ws"),
        );
        let rep = ingest_semantic(
            &mut s,
            S,
            self.root.path(),
            &IngestOptions::default(),
            &mut ad,
            ctx,
        )
        .unwrap();
        (rep, self.calls.get() - before)
    }
    fn dump(&self) -> Vec<String> {
        let s = self.store();
        dump(&s)
    }
}

fn dump(s: &Store) -> Vec<String> {
    let mut all = Vec::new();
    for sql in [
        "SELECT id, kind, path, name, start_line, end_line, content_hash FROM nodes",
        "SELECT id, from_id, to_id, kind, certainty, status FROM edge_assertions",
        "SELECT id, artifact_id, path, snippet FROM evidence",
        "SELECT node_id, body FROM node_fts",
    ] {
        let mut st = s.connection().prepare(sql).unwrap();
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                Ok((0..n)
                    .map(|i| match r.get_ref(i).unwrap() {
                        rusqlite::types::ValueRef::Text(t) => {
                            String::from_utf8_lossy(t).into_owned()
                        }
                        v => format!("{v:?}"),
                    })
                    .collect::<Vec<_>>()
                    .join("|"))
            })
            .unwrap();
        all.extend(rows.map(Result::unwrap));
    }
    all.sort();
    all
}

fn clean(doc: &str) -> Vec<String> {
    let r = Rig::new(doc);
    r.run("ctx");
    r.dump()
}

fn concept_count(r: &Rig) -> usize {
    r.dump().iter().filter(|l| l.contains("|concept|")).count()
}

#[test]
fn one_section_edit_reextracts_only_that_section_and_equals_clean_rebuild() {
    let doc = guide();
    let r = Rig::new(&doc);
    let (first, calls) = r.run("ctx");
    assert_eq!(
        calls, 7,
        "7 sections have a body (the Taxes child included)"
    );
    assert!(first.index.failed.is_empty());
    assert_eq!(r.dump(), clean(&doc), "baseline");

    let edited = doc.replace(
        "Audit records every change.",
        "Audit records every single change.",
    );
    r.write(&edited);
    let (rep, calls) = r.run("ctx");
    assert_eq!(rep.index.extracted, ["guide.md"]);
    assert_eq!(calls, 1, "exactly the edited section is sent to the model");
    assert_eq!(
        rep.analyzed_sections, 1,
        "and only that section reaches the analyzer"
    );
    assert_eq!(r.dump(), clean(&edited));
}

#[test]
fn whitespace_only_edit_and_unchanged_reruns_make_no_calls() {
    let doc = guide();
    let r = Rig::new(&doc);
    r.run("ctx");
    assert_eq!(r.run("ctx").1, 0, "no-op");
    r.write(&format!(
        "{}\n\n",
        doc.replace("The ledger stores", "The   ledger   stores")
    ));
    let (rep, calls) = r.run("ctx");
    assert_eq!(
        rep.index.extracted,
        ["guide.md"],
        "bytes changed, so the file is re-extracted structurally"
    );
    assert_eq!(
        calls, 0,
        "but normalised section text is identical: no model call"
    );
    assert_eq!(rep.analyzed_sections, 0);
}

#[test]
fn reorder_move_and_delete_need_no_calls_and_equal_clean_rebuild() {
    let doc = guide();
    let r = Rig::new(&doc);
    r.run("ctx");
    // swap two sibling sections
    let swapped = doc
        .replace("## Audit", "## TMP")
        .replace("## Reports", "## Audit")
        .replace("## TMP", "## Reports")
        .replace(
            "Audit records every change. Audit exports a monthly report.",
            "@@A@@",
        )
        .replace(
            "Reports summarise revenue. Reports are cached nightly.",
            "Audit records every change. Audit exports a monthly report.",
        )
        .replace(
            "@@A@@",
            "Reports summarise revenue. Reports are cached nightly.",
        );
    r.write(&swapped);
    let (rep, calls) = r.run("ctx");
    assert_eq!(
        (calls, rep.analyzed_sections),
        (0, 0),
        "swapped bodies are recognised by hash (moved)"
    );
    assert_eq!(r.dump(), clean(&swapped), "swap");
    // re-parent "Taxes" under "Ledger"
    let taxes = "### Taxes\n\nTaxes are computed per region. Rounding follows local rules.\n\n";
    let moved = swapped
        .replace(taxes, "")
        .replace("## Billing", &format!("{taxes}## Billing"));
    r.write(&moved);
    let (rep, calls) = r.run("ctx");
    assert_eq!(
        (calls, rep.analyzed_sections),
        (0, 0),
        "moved section keeps its concepts"
    );
    assert_eq!(r.dump(), clean(&moved), "move");
    // delete a section: its concepts disappear
    let before = concept_count(&r);
    let deleted = moved.replace(
        "## Support\n\nSupport answers questions. Support escalates incidents.\n",
        "",
    );
    r.write(&deleted);
    let (_, calls) = r.run("ctx");
    assert_eq!(calls, 0);
    assert!(concept_count(&r) < before);
    assert_eq!(
        r.dump(),
        clean(&deleted),
        "delete leaves no orphan concepts"
    );
}

#[test]
fn split_and_merge_carry_grounded_concepts_without_calls() {
    let r = Rig::new("# Doc\n\nAlpha holds data. Beta sends mail. Gamma audits logs.\n");
    assert_eq!(r.run("ctx").1, 1);
    let split = "# Doc\n\nAlpha holds data. Beta sends mail.\n\n# Doc2\n\nGamma audits logs.\n";
    r.write(split);
    let (rep, calls) = r.run("ctx");
    assert_eq!(
        (calls, rep.analyzed_sections),
        (0, 0),
        "every old quote is still grounded in one of the new sections"
    );
    assert_eq!(r.dump(), clean(split), "split");
    let merged = "# Doc\n\nAlpha holds data. Beta sends mail. Gamma audits logs.\n";
    r.write(merged);
    let (rep, calls) = r.run("ctx");
    assert_eq!((calls, rep.analyzed_sections), (0, 0));
    assert_eq!(r.dump(), clean(merged), "merge");
}

#[test]
fn repeated_headings_do_not_collide_and_inserting_one_reextracts_only_it() {
    let two = "# Notes\n\nFirst note text. It is long enough.\n\n# Notes\n\nSecond note text. It is also long.\n";
    let r = Rig::new(two);
    assert_eq!(r.run("ctx").1, 2);
    let three = "# Notes\n\nFirst note text. It is long enough.\n\n# Notes\n\nInserted note text. Brand new content.\n\n# Notes\n\nSecond note text. It is also long.\n";
    r.write(three);
    let (rep, calls) = r.run("ctx");
    assert_eq!(
        calls, 1,
        "only the inserted section; the shifted '-3' is recognised by hash"
    );
    assert_eq!(rep.analyzed_sections, 1);
    assert_eq!(r.dump(), clean(three));
}

#[test]
fn invalidation_by_context_reextracts_everything_but_dependency_alone_does_not() {
    let doc = guide();
    let r = Rig::new(&doc);
    r.run("ctx");
    // a structural invalidation (dependency on a changed input) re-extracts the
    // file but unchanged sections still cost no model call
    let mut s = r.store();
    s.set_dependencies(S, "guide.md", &[("other.md".into(), "includes".into())])
        .unwrap();
    drop(s);
    std::fs::write(
        r.root.path().join("other.md"),
        "# Other\n\nSomething changed here today.\n",
    )
    .unwrap();
    let (rep, calls) = r.run("ctx");
    assert!(rep.index.extracted.contains(&"guide.md".to_string()));
    assert_eq!(
        calls, 1,
        "only the new file's section; guide.md sections are unchanged"
    );
    // a different workspace policy / context fingerprint invalidates all sections
    let (_, calls) = r.run("ctx-v2");
    assert_eq!(calls, 8, "7 guide sections + 1 other section");
}

#[test]
fn failed_edit_keeps_stale_concepts_visible_and_recovers_next_run() {
    let doc = guide();
    let r = Rig::new(&doc);
    r.run("ctx");
    let edited = doc.replace(
        "Support answers questions.",
        "Support answers every question.",
    );
    r.write(&edited);
    r.down.set(true);
    let (rep, _) = r.run("ctx");
    assert_eq!(rep.index.failed.len(), 1);
    let s = r.store();
    let dirty: i64 = s
        .connection()
        .query_row("SELECT COUNT(*) FROM dirty_journal", [], |r| r.get(0))
        .unwrap();
    assert_eq!(dirty, 1, "stale is visible");
    assert!(
        r.dump()
            .iter()
            .any(|l| l.contains("Support answers questions")),
        "old data kept, not lost"
    );
    drop(s);
    r.down.set(false);
    let (rep, calls) = r.run("ctx");
    assert!(rep.index.failed.is_empty());
    assert_eq!(calls, 1, "only the failed section is retried");
    assert_eq!(r.dump(), clean(&edited));
}

#[test]
fn corrupt_or_missing_section_state_falls_back_safely() {
    let doc = guide();
    let r = Rig::new(&doc);
    r.run("ctx");
    let mut s = r.store();
    s.cache_put(&format!("state::section::{S}"), "not json at all")
        .unwrap();
    drop(s);
    let edited = format!("{doc}\n");
    r.write(&edited);
    let (rep, calls) = r.run("ctx");
    assert!(rep.index.failed.is_empty());
    assert_eq!(
        calls, 0,
        "state lost, but the persisted adapter cache answers every section"
    );
    assert_eq!(r.dump(), clean(&edited));
}
