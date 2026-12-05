//! T1.08.A — adaptive extraction controller: routing policy, modes, quota and
//! bounded retries around a [`SemanticAdapter`].
//!
//! | mode | behavior |
//! |---|---|
//! | `Structural` | deterministic only: **zero model calls**, whatever the cache holds |
//! | `Semantic` | every non-empty section is sent to the model |
//! | `Adaptive` (default) | only prose-like sections (enough words, mostly letters) |
//! | `Deep` | like semantic, `deep_multiplier`× budget, and each section is analysed in two independent passes; only concepts both passes agree on are kept (a cross-check, not truth) |
//!
//! The call budget counts provider calls, not cache hits (a cached answer is
//! always served). When it runs out the section is reported as *deferred*
//! ([`SemanticError::BudgetExhausted`]): the run is partial and the remaining
//! work is retried next run, never silently dropped. Provider failures and
//! timeouts are retried with exponential backoff up to `retry_attempts` total
//! attempts, each attempt spending budget; malformed or denied replies are not
//! retried.

use std::time::Duration;

use crate::semantic_adapter::{
    Analysis, Concept, SectionAnalyzer, SemanticAdapter, SemanticError, SemanticProvider,
    SemanticRequest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Structural,
    Semantic,
    Adaptive,
    Deep,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "structural" => Some(Self::Structural),
            "semantic" => Some(Self::Semantic),
            "adaptive" => Some(Self::Adaptive),
            "deep" => Some(Self::Deep),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Structural => "structural",
            Self::Semantic => "semantic",
            Self::Adaptive => "adaptive",
            Self::Deep => "deep",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RoutePolicy {
    pub mode: Mode,
    /// Provider calls allowed per controller (per run); deep mode multiplies it.
    pub max_model_calls: usize,
    pub deep_multiplier: usize,
    /// Total attempts per request (>= 1); 1 = no retry.
    pub retry_attempts: u32,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    /// Adaptive routing: minimum words and minimum percentage of alphabetic
    /// characters for a section to count as prose.
    pub min_words: usize,
    pub min_alpha_percent: usize,
}

impl Default for RoutePolicy {
    fn default() -> Self {
        Self {
            mode: Mode::Adaptive,
            max_model_calls: 100,
            deep_multiplier: 4,
            retry_attempts: 3,
            base_backoff: Duration::from_millis(200),
            max_backoff: Duration::from_secs(5),
            min_words: 8,
            min_alpha_percent: 60,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub routed: usize,
    pub skipped: usize,
    pub retries: usize,
    pub deferred: usize,
}

pub struct Controller<P: SemanticProvider> {
    adapter: SemanticAdapter<P>,
    policy: RoutePolicy,
    baseline_calls: usize,
    stats: Stats,
}

impl<P: SemanticProvider> Controller<P> {
    pub fn new(adapter: SemanticAdapter<P>, policy: RoutePolicy) -> Self {
        let baseline_calls = adapter.calls();
        Self {
            adapter,
            policy,
            baseline_calls,
            stats: Stats::default(),
        }
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    pub fn policy(&self) -> &RoutePolicy {
        &self.policy
    }

    fn budget(&self) -> usize {
        match self.policy.mode {
            Mode::Deep => self
                .policy
                .max_model_calls
                .saturating_mul(self.policy.deep_multiplier),
            _ => self.policy.max_model_calls,
        }
    }

    fn spent(&self) -> usize {
        self.adapter.calls() - self.baseline_calls
    }

    fn is_prose(&self, text: &str) -> bool {
        let words = text.split_whitespace().count();
        let (mut alpha, mut total) = (0usize, 0usize);
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            total += 1;
            alpha += usize::from(c.is_alphabetic());
        }
        words >= self.policy.min_words
            && total > 0
            && alpha * 100 >= total * self.policy.min_alpha_percent
    }

    fn backoff(&self, retry_index: u32) -> Duration {
        let factor = 1u32
            .checked_shl(retry_index.saturating_sub(1))
            .unwrap_or(u32::MAX);
        self.policy
            .base_backoff
            .saturating_mul(factor)
            .min(self.policy.max_backoff)
    }

    /// One logical request: budget gate, then bounded retries of transient
    /// failures. Cached answers are served even when the budget is spent.
    fn attempt(&mut self, req: &SemanticRequest<'_>) -> Result<Analysis, SemanticError> {
        let attempts = self.policy.retry_attempts.max(1);
        let mut retry = 0u32;
        loop {
            if self.spent() >= self.budget() && !self.adapter.has_cached(req) {
                self.stats.deferred += 1;
                return Err(SemanticError::BudgetExhausted(self.budget()));
            }
            match self.adapter.analyze(req) {
                Err(SemanticError::Provider(_) | SemanticError::Timeout)
                    if retry + 1 < attempts =>
                {
                    retry += 1;
                    self.stats.retries += 1;
                    std::thread::sleep(self.backoff(retry));
                }
                Err(SemanticError::BudgetExhausted(n)) => {
                    self.stats.deferred += 1;
                    return Err(SemanticError::BudgetExhausted(n));
                }
                other => return other,
            }
        }
    }

    /// Two independent passes (distinct cache contexts); keep what both found.
    fn deep(&mut self, req: &SemanticRequest<'_>) -> Result<Analysis, SemanticError> {
        let (ca, cb) = (
            format!("{}|deep-a", req.context_fingerprint),
            format!("{}|deep-b", req.context_fingerprint),
        );
        let ra = SemanticRequest {
            context_fingerprint: &ca,
            ..req.clone()
        };
        let rb = SemanticRequest {
            context_fingerprint: &cb,
            ..req.clone()
        };
        let a = self.attempt(&ra)?;
        let b = self.attempt(&rb)?;
        let key = |n: &str| -> String {
            n.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let in_b: Vec<String> = b.concepts.iter().map(|c| key(&c.name)).collect();
        let kept: Vec<Concept> = a
            .concepts
            .iter()
            .filter(|c| in_b.contains(&key(&c.name)))
            .cloned()
            .collect();
        let names: Vec<String> = kept.iter().map(|c| c.name.clone()).collect();
        let kept: Vec<Concept> = kept
            .into_iter()
            .map(|mut c| {
                c.relations.retain(|(_, t)| names.contains(t));
                c
            })
            .collect();
        let dropped = a.concepts.len().saturating_sub(kept.len());
        Ok(Analysis {
            concepts: kept,
            rejected: a.rejected + b.rejected + dropped,
            cache_hit: a.cache_hit && b.cache_hit,
        })
    }
}

impl<P: SemanticProvider> SectionAnalyzer for Controller<P> {
    fn analyze(&mut self, req: &SemanticRequest<'_>) -> Result<Analysis, SemanticError> {
        match self.policy.mode {
            Mode::Structural => {
                self.stats.skipped += 1;
                return Err(SemanticError::Skipped(
                    "structural mode makes no model calls".into(),
                ));
            }
            Mode::Adaptive if !self.is_prose(req.text) => {
                self.stats.skipped += 1;
                return Err(SemanticError::Skipped("section is not prose-like".into()));
            }
            _ => {}
        }
        self.stats.routed += 1;
        if self.policy.mode == Mode::Deep {
            return self.deep(req);
        }
        self.attempt(req)
    }
    fn calls(&self) -> usize {
        self.adapter.calls()
    }
    fn provider_info(&self) -> (String, String) {
        self.adapter.provider_info()
    }
    fn import_cache(&mut self, entries: Vec<(String, String)>) {
        self.adapter.import_cache(entries);
    }
    fn take_new_cache_entries(&mut self) -> Vec<(String, String)> {
        self.adapter.take_new_cache_entries()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::{ingest_semantic, IngestOptions};
    use crate::semantic_adapter::{Policy, ProviderError};
    use std::cell::Cell;

    /// Names a concept after the first word and quotes the whole text; can be
    /// told to fail the next N calls.
    struct Echo<'a> {
        calls: &'a Cell<usize>,
        fail_next: &'a Cell<usize>,
        names: &'a [&'a str],
    }
    impl SemanticProvider for Echo<'_> {
        fn id(&self) -> &str {
            "echo"
        }
        fn model(&self) -> &str {
            "echo-1"
        }
        fn is_external(&self) -> bool {
            false
        }
        fn complete(&self, p: &str, _: Duration) -> Result<String, ProviderError> {
            self.calls.set(self.calls.get() + 1);
            if self.fail_next.get() > 0 {
                self.fail_next.set(self.fail_next.get() - 1);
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
            let first = doc.split(' ').next().unwrap_or("x").to_string();
            let mut cs = vec![serde_json::json!({"name": first, "quote": doc})];
            // a second concept only on one of the two deep passes' wording
            for n in self.names {
                if doc.contains(n) {
                    cs.push(serde_json::json!({"name": n, "quote": n}));
                }
            }
            Ok(serde_json::json!({"concepts": cs}).to_string())
        }
    }

    const PROSE: &str =
        "The Ledger service stores every invoice and sends a receipt to the customer by mail.";

    fn req<'a>(text: &'a str, ctx: &'a str) -> SemanticRequest<'a> {
        SemanticRequest {
            source_id: "s",
            relative_path: "a.md",
            anchor: "x",
            text,
            context_fingerprint: ctx,
        }
    }

    struct Rig {
        calls: Cell<usize>,
        fail: Cell<usize>,
    }
    impl Rig {
        fn new() -> Self {
            Self {
                calls: Cell::new(0),
                fail: Cell::new(0),
            }
        }
        fn ctl(&self, mode: Mode, tweak: impl FnOnce(&mut RoutePolicy)) -> Controller<Echo<'_>> {
            let mut p = RoutePolicy {
                mode,
                base_backoff: Duration::from_millis(1),
                max_backoff: Duration::from_millis(2),
                ..RoutePolicy::default()
            };
            tweak(&mut p);
            Controller::new(
                SemanticAdapter::new(
                    Echo {
                        calls: &self.calls,
                        fail_next: &self.fail,
                        names: &[],
                    },
                    Policy::new("ws"),
                ),
                p,
            )
        }
    }

    #[test]
    fn structural_mode_makes_zero_model_calls_even_with_a_primed_cache() {
        let rig = Rig::new();
        let mut c = rig.ctl(Mode::Structural, |_| {});
        let r = c.analyze(&req(PROSE, "c"));
        assert!(matches!(r, Err(SemanticError::Skipped(_))));
        assert_eq!(rig.calls.get(), 0);
        assert_eq!(c.stats().skipped, 1);
        // prime the underlying cache through a semantic controller, then switch mode
        let mut sem = rig.ctl(Mode::Semantic, |_| {});
        sem.analyze(&req(PROSE, "c")).unwrap();
        let entries = sem.take_new_cache_entries();
        assert_eq!(rig.calls.get(), 1);
        c.import_cache(entries);
        assert!(
            matches!(c.analyze(&req(PROSE, "c")), Err(SemanticError::Skipped(_))),
            "structural ignores caches too"
        );
        assert_eq!(rig.calls.get(), 1);
    }

    #[test]
    fn adaptive_routes_prose_only_and_semantic_routes_everything() {
        let rig = Rig::new();
        let mut a = rig.ctl(Mode::Adaptive, |_| {});
        assert!(a.analyze(&req(PROSE, "c")).is_ok());
        for junk in [
            "ok",
            "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15",
            "-- ## >> == ** // ;; :: .. ,, !! ?? @@ %% ^^",
        ] {
            assert!(
                matches!(a.analyze(&req(junk, "c")), Err(SemanticError::Skipped(_))),
                "{junk}"
            );
        }
        assert_eq!(rig.calls.get(), 1);
        assert_eq!((a.stats().routed, a.stats().skipped), (1, 3));
        let mut s = rig.ctl(Mode::Semantic, |_| {});
        assert!(
            s.analyze(&req("ok", "c")).is_ok(),
            "semantic mode does not filter"
        );
        assert_eq!(rig.calls.get(), 2);
    }

    #[test]
    fn budget_exhaustion_defers_new_work_but_still_serves_the_cache() {
        let rig = Rig::new();
        let mut c = rig.ctl(Mode::Semantic, |p| p.max_model_calls = 2);
        let texts = [
            "alpha alpha alpha alpha alpha alpha alpha alpha",
            "bravo bravo bravo bravo bravo bravo bravo bravo",
            "charlie charlie charlie charlie charlie charlie charlie",
        ];
        c.analyze(&req(texts[0], "c")).unwrap();
        c.analyze(&req(texts[1], "c")).unwrap();
        assert_eq!(
            c.analyze(&req(texts[2], "c")),
            Err(SemanticError::BudgetExhausted(2))
        );
        assert_eq!(rig.calls.get(), 2, "no call beyond the budget");
        assert!(
            c.analyze(&req(texts[0], "c")).unwrap().cache_hit,
            "cached answers are free"
        );
        assert_eq!(c.stats().deferred, 1);
    }

    #[test]
    fn deep_mode_has_a_larger_budget_and_keeps_only_concepts_both_passes_agree_on() {
        let rig = Rig::new();
        let mut c = rig.ctl(Mode::Deep, |p| {
            p.max_model_calls = 1;
            p.deep_multiplier = 4;
        });
        let a = c.analyze(&req(PROSE, "c")).unwrap();
        assert_eq!(rig.calls.get(), 2, "two independent passes");
        assert!(!a.concepts.is_empty());
        // the two passes use different context labels, so both are cached separately
        assert!(c.analyze(&req(PROSE, "c")).unwrap().cache_hit);
        assert_eq!(rig.calls.get(), 2);
    }

    #[test]
    fn transient_failures_retry_with_backoff_and_each_attempt_spends_budget() {
        let rig = Rig::new();
        rig.fail.set(2);
        let mut c = rig.ctl(Mode::Semantic, |p| p.retry_attempts = 3);
        let t = std::time::Instant::now();
        assert!(c.analyze(&req(PROSE, "c")).is_ok());
        assert_eq!(rig.calls.get(), 3);
        assert_eq!(c.stats().retries, 2);
        assert!(
            t.elapsed() >= Duration::from_millis(2),
            "backoff was applied"
        );
        // attempts are bounded
        let rig2 = Rig::new();
        rig2.fail.set(10);
        let mut c2 = rig2.ctl(Mode::Semantic, |p| p.retry_attempts = 2);
        assert!(matches!(
            c2.analyze(&req(PROSE, "c")),
            Err(SemanticError::Provider(_))
        ));
        assert_eq!(rig2.calls.get(), 2);
        // a retry never exceeds the budget
        let rig3 = Rig::new();
        rig3.fail.set(10);
        let mut c3 = rig3.ctl(Mode::Semantic, |p| {
            p.retry_attempts = 5;
            p.max_model_calls = 2;
        });
        assert!(c3.analyze(&req(PROSE, "c")).is_err());
        assert_eq!(rig3.calls.get(), 2);
    }

    #[test]
    fn denied_or_malformed_replies_are_not_retried() {
        struct Bad;
        impl SemanticProvider for Bad {
            fn id(&self) -> &str {
                "bad"
            }
            fn model(&self) -> &str {
                "m"
            }
            fn is_external(&self) -> bool {
                false
            }
            fn complete(&self, _: &str, _: Duration) -> Result<String, ProviderError> {
                Ok("not json".into())
            }
        }
        let mut c = Controller::new(
            SemanticAdapter::new(Bad, Policy::new("ws")),
            RoutePolicy {
                mode: Mode::Semantic,
                ..RoutePolicy::default()
            },
        );
        assert!(matches!(
            c.analyze(&req(PROSE, "c")),
            Err(SemanticError::Malformed(_))
        ));
        assert_eq!(c.calls(), 1);
        assert_eq!(c.stats().retries, 0);
    }

    #[test]
    fn deep_cross_check_drops_concepts_the_second_pass_does_not_confirm() {
        struct Flaky(Cell<usize>);
        impl SemanticProvider for Flaky {
            fn id(&self) -> &str {
                "flaky"
            }
            fn model(&self) -> &str {
                "m"
            }
            fn is_external(&self) -> bool {
                false
            }
            fn complete(&self, _: &str, _: Duration) -> Result<String, ProviderError> {
                let n = self.0.get();
                self.0.set(n + 1);
                // both passes find "Ledger"; each also invents a different extra concept
                let extra = if n == 0 { "stores" } else { "receipt" };
                Ok(serde_json::json!({"concepts":[
                    {"name":"Ledger","quote":"The Ledger service"},
                    {"name": extra, "quote": extra}
                ]})
                .to_string())
            }
        }
        let mut c = Controller::new(
            SemanticAdapter::new(Flaky(Cell::new(0)), Policy::new("ws")),
            RoutePolicy {
                mode: Mode::Deep,
                ..RoutePolicy::default()
            },
        );
        let a = c.analyze(&req(PROSE, "c")).unwrap();
        let names: Vec<&str> = a.concepts.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(
            names,
            ["Ledger"],
            "only the concept both passes agree on is kept"
        );
        assert_eq!(a.rejected, 1, "the unconfirmed one is counted, not hidden");
        assert!(a.concepts.iter().all(|x| PROSE.contains(&x.quote)));
    }

    #[test]
    fn mode_names_round_trip() {
        for m in [Mode::Structural, Mode::Semantic, Mode::Adaptive, Mode::Deep] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::parse("turbo"), None);
        assert_eq!(RoutePolicy::default().mode, Mode::Adaptive);
    }

    fn write(root: &std::path::Path, rel: &str, body: &str) {
        std::fs::write(root.join(rel), body).unwrap();
    }

    #[test]
    fn partial_ingest_stays_stale_with_remaining_work_then_completes() {
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let sections: String = ["alpha", "bravo", "charlie", "delta"]
            .iter()
            .map(|w| format!("## {w}\n{}\n", format!("{w} ").repeat(12)))
            .collect();
        write(r.path(), "a.md", &format!("# Top\n{sections}"));
        let mut store = groundgraph_store::Store::open(d.path().join("g.sqlite")).unwrap();
        store.migrate().unwrap();
        let o = IngestOptions::default();
        let sid = "11111111-1111-4111-8111-111111111111";
        let rig = Rig::new();
        let mut c = rig.ctl(Mode::Semantic, |p| p.max_model_calls = 2);
        let first = ingest_semantic(&mut store, sid, r.path(), &o, &mut c, "ctx").unwrap();
        assert_eq!(first.model_calls, 2);
        assert_eq!(first.deferred_sections, 2);
        assert_eq!(
            first.index.failed.len(),
            1,
            "file is reported partial/stale"
        );
        assert!(first.index.failed[0].1.contains("partial"));
        let dirty: i64 = store
            .connection()
            .query_row("SELECT COUNT(*) FROM dirty_journal", [], |r| r.get(0))
            .unwrap();
        assert_eq!(dirty, 1);
        // next run with a fresh budget does only the remaining work
        let rig2 = Rig::new();
        let mut c2 = rig2.ctl(Mode::Semantic, |p| p.max_model_calls = 10);
        let second = ingest_semantic(&mut store, sid, r.path(), &o, &mut c2, "ctx").unwrap();
        assert_eq!(second.model_calls, 2, "only the two deferred sections");
        assert!(second.index.failed.is_empty());
        let dirty: i64 = store
            .connection()
            .query_row("SELECT COUNT(*) FROM dirty_journal", [], |r| r.get(0))
            .unwrap();
        assert_eq!(dirty, 0);
    }

    #[test]
    fn structural_mode_through_ingest_calls_no_model_and_marks_nothing_stale() {
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write(r.path(), "a.md", &format!("# T\n{PROSE}\n"));
        let mut store = groundgraph_store::Store::open(d.path().join("g.sqlite")).unwrap();
        store.migrate().unwrap();
        let rig = Rig::new();
        let mut c = rig.ctl(Mode::Structural, |_| {});
        let rep = ingest_semantic(
            &mut store,
            "11111111-1111-4111-8111-111111111111",
            r.path(),
            &IngestOptions::default(),
            &mut c,
            "ctx",
        )
        .unwrap();
        assert_eq!(rig.calls.get(), 0);
        assert!(rep.index.failed.is_empty());
        assert_eq!(rep.skipped_sections, 1);
        assert_eq!(rep.model_calls, 0);
    }
}
