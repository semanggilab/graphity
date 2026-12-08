//! T1.08.B / V08 — black-box verification of the adaptive extraction controller.
//!
//! Acceptance (R08): "Structural mode makes zero model calls; budget exhaustion
//! reports partial". Everything runs through `ingest_semantic` on synthetic
//! fixtures with counting providers and real shell workers; no network.

use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

use graphity_engine::command_provider::CommandProvider;
use graphity_engine::controller::{Controller, Mode, RoutePolicy};
use graphity_engine::ingest::{ingest_semantic, IngestOptions, IngestReport};
use graphity_engine::semantic_adapter::{Policy, ProviderError, SemanticAdapter, SemanticProvider};
use graphity_store::Store;

const S: &str = "11111111-1111-4111-8111-111111111111";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/graphity_t1/sections")
            .join(name),
    )
    .unwrap()
}

/// One concept per sentence; `fail` fails the next N calls; `flaky_extra`
/// invents a different extra concept on every call (to exercise deep mode).
struct Frozen<'a> {
    calls: &'a Cell<usize>,
    fail: &'a Cell<usize>,
    flaky_extra: bool,
}
impl SemanticProvider for Frozen<'_> {
    fn id(&self) -> &str {
        "frozen"
    }
    fn model(&self) -> &str {
        "frozen-1"
    }
    fn is_external(&self) -> bool {
        false
    }
    fn complete(&self, p: &str, _: Duration) -> Result<String, ProviderError> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        if self.fail.get() > 0 {
            self.fail.set(self.fail.get() - 1);
            return Err(ProviderError::Failed("transient".into()));
        }
        let doc = p
            .split("<<<DOCUMENT\n")
            .nth(1)
            .and_then(|r| r.split("\nDOCUMENT>>>").next())
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let first: Vec<&str> = doc.split(' ').take(3).collect();
        let mut cs = vec![serde_json::json!({"name": first.join(" "), "quote": first.join(" ")})];
        if self.flaky_extra {
            let w = doc.split(' ').nth(3 + n % 2).unwrap_or("x").to_string();
            cs.push(serde_json::json!({"name": w.clone(), "quote": w}));
        }
        Ok(serde_json::json!({"concepts": cs}).to_string())
    }
}

struct Rig {
    db: tempfile::TempDir,
    root: tempfile::TempDir,
    calls: Cell<usize>,
    fail: Cell<usize>,
}
impl Rig {
    fn new(doc: &str) -> Self {
        let r = Self {
            db: tempfile::tempdir().unwrap(),
            root: tempfile::tempdir().unwrap(),
            calls: Cell::new(0),
            fail: Cell::new(0),
        };
        std::fs::write(r.root.path().join("doc.md"), doc).unwrap();
        r
    }
    fn store(&self) -> Store {
        let mut s = Store::open(self.db.path().join("g.sqlite")).unwrap();
        s.migrate().unwrap();
        s
    }
    fn controller(
        &self,
        mode: Mode,
        flaky: bool,
        tweak: impl FnOnce(&mut RoutePolicy),
    ) -> Controller<Frozen<'_>> {
        let mut p = RoutePolicy {
            mode,
            base_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(2),
            ..RoutePolicy::default()
        };
        tweak(&mut p);
        Controller::new(
            SemanticAdapter::new(
                Frozen {
                    calls: &self.calls,
                    fail: &self.fail,
                    flaky_extra: flaky,
                },
                Policy::new("ws"),
            ),
            p,
        )
    }
    fn run(&self, c: &mut Controller<Frozen<'_>>, ctx: &str) -> IngestReport {
        let mut s = self.store();
        ingest_semantic(
            &mut s,
            S,
            self.root.path(),
            &IngestOptions::default(),
            c,
            ctx,
        )
        .unwrap()
    }
    fn concepts(&self) -> Vec<String> {
        let s = self.store();
        let mut st = s
            .connection()
            .prepare("SELECT id FROM nodes WHERE kind='concept' ORDER BY id")
            .unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
    fn dirty(&self) -> i64 {
        self.store()
            .connection()
            .query_row("SELECT COUNT(*) FROM dirty_journal", [], |r| r.get(0))
            .unwrap()
    }
}

#[test]
fn structural_mode_makes_zero_model_calls_even_with_a_primed_cache() {
    let doc = fixture("guide.md");
    let r = Rig::new(&doc);
    // prime the persisted cache with a semantic run
    let rep = r.run(&mut r.controller(Mode::Semantic, false, |_| {}), "m");
    assert!(rep.model_calls > 0);
    let calls_after_prime = r.calls.get();
    std::fs::write(
        r.root.path().join("doc.md"),
        format!("{doc}\nExtra line for the guide.\n"),
    )
    .unwrap();
    let rep = r.run(&mut r.controller(Mode::Structural, false, |_| {}), "m2");
    assert_eq!(
        r.calls.get(),
        calls_after_prime,
        "no provider call in structural mode"
    );
    assert_eq!(
        (
            rep.model_calls,
            rep.deferred_sections,
            rep.index.failed.len()
        ),
        (0, 0, 0)
    );
    assert_eq!(
        (rep.skipped_sections, rep.analyzed_sections),
        (7, 0),
        "every section was seen and none routed"
    );
    assert!(
        r.concepts().is_empty(),
        "no semantic claim is produced or served in structural mode"
    );
    assert_eq!(r.dirty(), 0, "structural mode is complete, not partial");
}

#[test]
fn adaptive_sends_only_prose_sections() {
    let r = Rig::new(&fixture("routing.md"));
    let rep = r.run(&mut r.controller(Mode::Adaptive, false, |_| {}), "m");
    assert_eq!(rep.model_calls, 2, "the two prose sections only");
    assert_eq!(
        rep.skipped_sections, 3,
        "'TODO later', the number list and the symbol line"
    );
    assert_eq!(r.concepts().len(), 2);
    // semantic mode with a new context sends all five
    let rep = r.run(
        &mut r.controller(Mode::Semantic, false, |_| {}),
        "m-semantic",
    );
    assert_eq!(rep.analyzed_sections, 5);
}

#[test]
fn budget_exhaustion_reports_partial_resumes_and_converges_to_the_full_result() {
    let doc = fixture("guide.md");
    let full = Rig::new(&doc);
    full.run(&mut full.controller(Mode::Semantic, false, |_| {}), "m");
    let expected = full.concepts();

    let r = Rig::new(&doc);
    let mut total_calls = 0;
    let mut rounds = 0;
    loop {
        rounds += 1;
        let before = r.calls.get();
        let rep = r.run(
            &mut r.controller(Mode::Semantic, false, |p| p.max_model_calls = 3),
            "m",
        );
        let used = r.calls.get() - before;
        assert!(used <= 3, "round {rounds} used {used} calls, budget 3");
        total_calls += used;
        if rep.deferred_sections == 0 {
            assert!(rep.index.failed.is_empty());
            break;
        }
        assert_eq!(
            rep.index.failed.len(),
            1,
            "partial is reported, never silent"
        );
        assert!(rep.index.failed[0].1.contains("partial"));
        assert_eq!(r.dirty(), 1, "the file stays stale with its remaining work");
        assert!(rounds < 10);
    }
    assert_eq!(rounds, 3, "7 sections / budget 3 = 3 rounds");
    assert_eq!(
        total_calls, 7,
        "no section analysed twice across resumed runs"
    );
    assert_eq!(r.dirty(), 0);
    assert_eq!(
        r.concepts(),
        expected,
        "resumed result equals an uninterrupted run"
    );
}

#[test]
fn retries_are_bounded_and_never_exceed_the_budget() {
    let doc =
        "# T\n\nThe billing service stores every invoice and sends a receipt to the customer.\n";
    // transient failures recover within the attempt limit
    let r = Rig::new(doc);
    r.fail.set(2);
    let mut c = r.controller(Mode::Semantic, false, |p| p.retry_attempts = 3);
    let rep = r.run(&mut c, "m");
    assert_eq!(r.calls.get(), 3);
    assert_eq!(c.stats().retries, 2);
    assert!(rep.index.failed.is_empty());
    // a permanently failing provider is attempted exactly `retry_attempts` times
    let r = Rig::new(doc);
    r.fail.set(100);
    let rep = r.run(
        &mut r.controller(Mode::Semantic, false, |p| p.retry_attempts = 4),
        "m",
    );
    assert_eq!(r.calls.get(), 4);
    assert_eq!(rep.index.failed.len(), 1);
    assert_eq!(r.dirty(), 1);
    // retries spend the budget: budget 2 caps attempts even if more are allowed
    let r = Rig::new(doc);
    r.fail.set(100);
    r.run(
        &mut r.controller(Mode::Semantic, false, |p| {
            p.retry_attempts = 10;
            p.max_model_calls = 2;
        }),
        "m",
    );
    assert_eq!(r.calls.get(), 2);
}

#[cfg(unix)]
#[test]
fn real_worker_failures_and_timeouts_are_retried_then_reported() {
    let doc =
        "# T\n\nThe billing service stores every invoice and sends a receipt to the customer.\n";
    let r = Rig::new(doc);
    let counter = r
        .root
        .path()
        .parent()
        .unwrap()
        .join(format!("t108b-{}", std::process::id()));
    let _ = std::fs::remove_file(&counter);
    // fails twice (exit 1), then answers
    let script = format!(
        "cat >/dev/null; n=$(cat {c} 2>/dev/null || echo 0); echo $((n+1)) > {c}; \
         if [ $n -lt 2 ]; then echo oops >&2; exit 1; fi; echo '{{\"concepts\":[]}}'",
        c = counter.display()
    );
    let worker = |script: String| {
        let counter = counter.clone();
        CommandProvider {
            id: "w".into(),
            model: "m".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
            external: false,
            max_output_bytes: 4096,
            network: false,
            // T3.02.A: the retry counter lives outside the source root; the
            // worker must be granted that directory to maintain it.
            write_roots: vec![counter
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default()],
        }
    };
    let policy = RoutePolicy {
        mode: Mode::Semantic,
        base_backoff: Duration::from_millis(1),
        max_backoff: Duration::from_millis(2),
        ..RoutePolicy::default()
    };
    let mut c = Controller::new(
        SemanticAdapter::new(worker(script), Policy::new("ws")),
        policy.clone(),
    );
    let rep = {
        let mut s = r.store();
        ingest_semantic(
            &mut s,
            S,
            r.root.path(),
            &IngestOptions::default(),
            &mut c,
            "m",
        )
        .unwrap()
    };
    assert!(
        rep.index.failed.is_empty(),
        "files failed: {:?}",
        rep.index.failed
    );
    assert_eq!(c.stats().retries, 2);
    let _ = std::fs::remove_file(&counter);
    // a worker that always hangs: killed on every attempt, attempts bounded, run stays fast
    let r = Rig::new(&format!("{doc}\n"));
    let mut pol = Policy::new("ws");
    pol.timeout = Duration::from_millis(150);
    let mut c = Controller::new(
        SemanticAdapter::new(worker("sleep 30".into()), pol),
        RoutePolicy {
            retry_attempts: 3,
            ..policy
        },
    );
    let t = std::time::Instant::now();
    let rep = {
        let mut s = r.store();
        ingest_semantic(
            &mut s,
            S,
            r.root.path(),
            &IngestOptions::default(),
            &mut c,
            "m",
        )
        .unwrap()
    };
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(rep.index.failed.len(), 1);
    assert_eq!(c.stats().retries, 2);
}

#[test]
fn deep_mode_keeps_only_concepts_confirmed_by_two_independent_passes() {
    let r = Rig::new(
        "# T\n\nThe billing service stores every invoice and sends a receipt to the customer.\n",
    );
    let rep = r.run(&mut r.controller(Mode::Deep, true, |_| {}), "m");
    assert_eq!(r.calls.get(), 2, "two passes for the single section");
    let names = r.concepts();
    assert_eq!(
        names.len(),
        1,
        "{names:?}: the per-pass invented extras disagree and are dropped"
    );
    assert!(names[0].ends_with("concept::the-billing-service"));
    assert!(rep.rejected >= 1, "the disagreement is counted, not hidden");
}

#[test]
fn switching_modes_is_safe_and_reversible_without_new_calls() {
    let r = Rig::new(&fixture("guide.md"));
    r.run(
        &mut r.controller(Mode::Semantic, false, |_| {}),
        "mode:semantic",
    );
    let with_concepts = r.concepts();
    assert!(!with_concepts.is_empty());
    let calls = r.calls.get();
    // structural run: semantic claims are not part of the structural state
    r.run(
        &mut r.controller(Mode::Structural, false, |_| {}),
        "mode:structural",
    );
    assert!(r.concepts().is_empty());
    // back to semantic with the original context: persisted cache restores them for free
    r.run(
        &mut r.controller(Mode::Semantic, false, |_| {}),
        "mode:semantic",
    );
    assert_eq!(r.concepts(), with_concepts);
    assert_eq!(r.calls.get(), calls, "no additional provider calls");
}
