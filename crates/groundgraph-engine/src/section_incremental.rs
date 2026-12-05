//! T1.07.A — section-level incremental semantic extraction.
//!
//! Given the previous per-section records of a file and its new bytes, only
//! sections whose *normalised body hash* is new are sent to the semantic
//! adapter. Reconciliation order (cheapest, most specific first):
//!
//! 1. **unchanged** — same anchor and same body hash;
//! 2. **moved** — same body hash under a different anchor (re-parented, renamed
//!    heading, repeated-heading suffix shift): previous concepts are carried;
//! 3. **merged / split** — a new section's body equals the concatenation of
//!    consecutive previous bodies (or vice versa): concepts are carried only
//!    where their quote is still present in the new text;
//! 4. **changed** (same anchor, new hash) and **added** — re-extracted;
//! 5. **removed** — dropped.
//!
//! A carried concept is always re-checked against the new text (its grounding
//! quote must still occur). A different context fingerprint (dependency state,
//! workspace policy…) invalidates the whole file. If extraction of a changed
//! section fails, the previous record is kept (stale, retried next run) and the
//! failure is reported; nothing is silently dropped or pinned.
//!
//! The state holds section text (private content): persist it only inside the
//! workspace runtime directory; it is never shared across workspaces. Wiring
//! into the engine index loop and on-disk persistence are not part of this slice.

use std::collections::BTreeMap;

use groundgraph_core::NodeKind;
use groundgraph_store::SourceBatch;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::semantic_adapter::{
    attach, Analysis, Concept, SectionAnalyzer, SemanticError, SemanticRequest,
};
use crate::structured_extract::{detect_format, extract, ExtractError, Format, Limits};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionRecord {
    pub anchor: String,
    pub hash: String,
    /// Whitespace-normalised body (needed for split/merge reconciliation).
    pub text: String,
    pub concepts: Vec<Concept>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FileState {
    context: String,
    sections: Vec<SectionRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SectionState {
    files: BTreeMap<String, FileState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateReport {
    /// Provider calls actually made (adapter cache hits excluded).
    pub model_calls: usize,
    /// Anchors sent to the adapter (changed or added).
    pub reextracted: Vec<String>,
    pub unchanged: Vec<String>,
    pub moved: Vec<(String, String)>,
    pub merged: Vec<String>,
    pub split: Vec<String>,
    pub removed: Vec<String>,
    pub failed: Vec<(String, String)>,
    /// Sections the routing policy chose not to send to a model.
    pub skipped: Vec<String>,
    /// Sections left for a later run because the budget ran out (partial).
    pub deferred: Vec<String>,
    pub rejected: usize,
}

struct Unit {
    anchor: String,
    text: String,
    hash: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    unchanged: Vec<(usize, usize)>,
    moved: Vec<(usize, usize)>,
    merged: Vec<(usize, Vec<usize>)>,
    split: Vec<(usize, Vec<usize>)>,
    changed: Vec<(usize, usize)>,
    added: Vec<usize>,
    removed: Vec<usize>,
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

/// Sections (with line ranges) of a structural batch, own body only.
fn units(batch: &SourceBatch, text: &str) -> Vec<Unit> {
    let prefix = format!("doc::{}#", batch.relative_path);
    let lines: Vec<&str> = text.lines().collect();
    let mut secs: Vec<(u32, String, bool)> = batch
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::DocSection)
        .filter_map(|n| {
            let id = n.id.to_string();
            let anchor = id.strip_prefix(&prefix)?.to_string();
            let heading = n
                .metadata_json
                .as_deref()
                .is_some_and(|m| m.contains("\"heading_path\""));
            Some((n.start_line?, anchor, heading))
        })
        .collect();
    secs.sort_by_key(|s| s.0);
    let mut out = Vec::new();
    for (i, (start, anchor, heading)) in secs.iter().enumerate() {
        let from = (*start as usize).saturating_sub(1) + usize::from(*heading);
        let to = secs
            .get(i + 1)
            .map_or(lines.len(), |n| (n.0 as usize).saturating_sub(1))
            .min(lines.len());
        let body = if from < to {
            lines[from..to].join(" ")
        } else {
            String::new()
        };
        let t = norm(&body);
        out.push(Unit {
            anchor: anchor.clone(),
            hash: hash(&t),
            text: t,
        });
    }
    out
}

/// Smallest run (>= 2) of consecutive `items` whose texts join to `target`.
fn find_run(target: &str, items: &[(usize, &str)]) -> Option<Vec<usize>> {
    for s in 0..items.len() {
        let mut joined = String::new();
        for (n, (_, t)) in items[s..].iter().enumerate() {
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(t);
            if !target.starts_with(&joined) {
                break;
            }
            if n >= 1 && joined == target {
                return Some(items[s..=s + n].iter().map(|(i, _)| *i).collect());
            }
        }
    }
    None
}

fn plan(prev: &[SectionRecord], cur: &[Unit]) -> Plan {
    let mut p = Plan::default();
    let mut up = vec![false; prev.len()];
    let mut uc = vec![false; cur.len()];
    // 1. unchanged
    for (i, c) in cur.iter().enumerate() {
        if let Some(j) = prev
            .iter()
            .position(|r| r.anchor == c.anchor && r.hash == c.hash)
            .filter(|j| !up[*j])
        {
            up[j] = true;
            uc[i] = true;
            p.unchanged.push((i, j));
        }
    }
    // 2. moved (identical non-empty body, different anchor)
    for (i, c) in cur.iter().enumerate() {
        if uc[i] || c.text.is_empty() {
            continue;
        }
        if let Some(j) = (0..prev.len()).find(|j| !up[*j] && prev[*j].hash == c.hash) {
            up[j] = true;
            uc[i] = true;
            p.moved.push((i, j));
        }
    }
    // 3. merged / split among the leftovers
    for (i, c) in cur.iter().enumerate() {
        if uc[i] || c.text.is_empty() {
            continue;
        }
        let left: Vec<(usize, &str)> = (0..prev.len())
            .filter(|j| !up[*j] && !prev[*j].text.is_empty())
            .map(|j| (j, prev[j].text.as_str()))
            .collect();
        if let Some(run) = find_run(&c.text, &left) {
            for j in &run {
                up[*j] = true;
            }
            uc[i] = true;
            p.merged.push((i, run));
        }
    }
    for (j, r) in prev.iter().enumerate() {
        if up[j] || r.text.is_empty() {
            continue;
        }
        let left: Vec<(usize, &str)> = (0..cur.len())
            .filter(|i| !uc[*i] && !cur[*i].text.is_empty())
            .map(|i| (i, cur[i].text.as_str()))
            .collect();
        if let Some(run) = find_run(&r.text, &left) {
            for i in &run {
                uc[*i] = true;
            }
            up[j] = true;
            p.split.push((j, run));
        }
    }
    // 4. changed / added, 5. removed
    for (i, c) in cur.iter().enumerate() {
        if uc[i] {
            continue;
        }
        match (0..prev.len()).find(|j| !up[*j] && prev[*j].anchor == c.anchor) {
            Some(j) => {
                up[j] = true;
                p.changed.push((i, j));
            }
            None => p.added.push(i),
        }
    }
    p.removed = (0..prev.len()).filter(|j| !up[*j]).collect();
    p
}

/// Keep only concepts still grounded in `text`; relations only to survivors.
fn carry(from: &[Concept], text: &str) -> Vec<Concept> {
    let kept: Vec<Concept> = from
        .iter()
        .filter(|c| text.contains(&c.quote))
        .cloned()
        .collect();
    let names: Vec<String> = kept.iter().map(|c| c.name.clone()).collect();
    kept.into_iter()
        .map(|mut c| {
            c.relations.retain(|(_, t)| names.contains(t));
            c
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct SectionExtractor {
    state: SectionState,
}

impl SectionExtractor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop state of a deleted/renamed-away file.
    pub fn forget(&mut self, source_id: &str, relative_path: &str) {
        self.state
            .files
            .remove(&format!("{source_id}\u{0}{relative_path}"));
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.state).unwrap_or_default()
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        Ok(Self {
            state: serde_json::from_str(s)?,
        })
    }

    pub fn update<A: SectionAnalyzer>(
        &mut self,
        adapter: &mut A,
        source_id: &str,
        relative_path: &str,
        bytes: &[u8],
        context: &str,
        limits: &Limits,
    ) -> Result<(SourceBatch, UpdateReport), ExtractError> {
        let mut batch = extract(source_id, relative_path, bytes, limits)?;
        let mut report = UpdateReport::default();
        if !matches!(
            detect_format(relative_path),
            Some(Format::Markdown | Format::Text | Format::Html)
        ) {
            return Ok((batch, report));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| ExtractError::NotUtf8)?;
        let cur = units(&batch, text);
        let key = format!("{source_id}\u{0}{relative_path}");
        let prev: Vec<SectionRecord> = self
            .state
            .files
            .get(&key)
            .filter(|f| f.context == context)
            .map(|f| f.sections.clone())
            .unwrap_or_default();
        let pl = plan(&prev, &cur);
        let calls_before = adapter.calls();
        let (provider, model) = adapter.provider_info();

        let mut concepts: Vec<Option<Vec<Concept>>> = vec![None; cur.len()];
        let mut records: Vec<Option<SectionRecord>> = vec![None; cur.len()];
        let name = |i: usize| cur[i].anchor.clone();
        let mut retry: Vec<(usize, Option<usize>)> = Vec::new();
        for &(i, j) in &pl.unchanged {
            concepts[i] = Some(prev[j].concepts.clone());
            records[i] = Some(SectionRecord {
                anchor: name(i),
                hash: cur[i].hash.clone(),
                text: cur[i].text.clone(),
                concepts: prev[j].concepts.clone(),
            });
            report.unchanged.push(name(i));
        }
        for &(i, j) in &pl.moved {
            let c = carry(&prev[j].concepts, &cur[i].text);
            report.moved.push((prev[j].anchor.clone(), name(i)));
            concepts[i] = Some(c);
        }
        for (i, js) in &pl.merged {
            let mut all: Vec<Concept> = Vec::new();
            for j in js {
                for c in carry(&prev[*j].concepts, &cur[*i].text) {
                    if !all.iter().any(|a| a.name == c.name) {
                        all.push(c);
                    }
                }
            }
            report.merged.push(name(*i));
            if all.is_empty() && js.iter().any(|j| !prev[*j].concepts.is_empty()) {
                retry.push((*i, None)); // nothing stayed grounded: extract afresh
            } else {
                concepts[*i] = Some(all);
            }
        }
        for (j, is) in &pl.split {
            for i in is {
                let c = carry(&prev[*j].concepts, &cur[*i].text);
                if c.is_empty() && !cur[*i].text.is_empty() && !prev[*j].concepts.is_empty() {
                    retry.push((*i, None)); // ungrounded after the split: extract afresh
                } else {
                    concepts[*i] = Some(c);
                }
            }
            report.split.push(prev[*j].anchor.clone());
        }
        let work: Vec<(usize, Option<usize>)> = pl
            .changed
            .iter()
            .map(|&(i, j)| (i, Some(j)))
            .chain(pl.added.iter().map(|&i| (i, None)))
            .chain(retry)
            .collect();
        for (i, old) in work {
            if cur[i].text.is_empty() {
                concepts[i] = Some(Vec::new());
                continue;
            }
            let req = SemanticRequest {
                source_id,
                relative_path,
                anchor: &cur[i].anchor,
                text: &cur[i].text,
                context_fingerprint: context,
            };
            report.reextracted.push(name(i));
            match adapter.analyze(&req) {
                Ok(a) => {
                    report.rejected += a.rejected;
                    concepts[i] = Some(a.concepts);
                }
                Err(SemanticError::Skipped(_)) => {
                    report.reextracted.pop();
                    report.skipped.push(name(i));
                    concepts[i] = Some(Vec::new());
                }
                Err(e) => {
                    if matches!(e, SemanticError::BudgetExhausted(_)) {
                        report.deferred.push(name(i));
                    } else {
                        report.failed.push((name(i), e.to_string()));
                    }
                    if let Some(j) = old {
                        // keep the stale record so the next run retries
                        concepts[i] = Some(prev[j].concepts.clone());
                        records[i] = Some(prev[j].clone());
                    }
                }
            }
        }
        for (i, c) in concepts.iter().enumerate() {
            let list = c.clone().unwrap_or_default();
            if records[i].is_none() && c.is_some() {
                records[i] = Some(SectionRecord {
                    anchor: name(i),
                    hash: cur[i].hash.clone(),
                    text: cur[i].text.clone(),
                    concepts: list.clone(),
                });
            }
            if !list.is_empty() {
                let a = Analysis {
                    concepts: list,
                    rejected: 0,
                    cache_hit: true,
                };
                attach(&mut batch, &cur[i].anchor, &a, &provider, &model);
            }
        }
        report.removed = pl.removed.iter().map(|j| prev[*j].anchor.clone()).collect();
        report.model_calls = adapter.calls() - calls_before;
        self.state.files.insert(
            key,
            FileState {
                context: context.to_string(),
                sections: records.into_iter().flatten().collect(),
            },
        );
        Ok((batch, report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_adapter::{Policy, ProviderError, SemanticAdapter, SemanticProvider};
    use std::cell::Cell;
    use std::time::Duration;

    /// Names a concept after the first word of the document and quotes the
    /// whole (normalised) document, so output is always grounded.
    struct Echo<'a> {
        fail: &'a Cell<bool>,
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
            if self.fail.get() {
                return Err(ProviderError::Failed("down".into()));
            }
            let doc = p
                .split("<<<DOCUMENT\n")
                .nth(1)
                .and_then(|r| r.split("\nDOCUMENT>>>").next())
                .unwrap_or("");
            let doc = norm(doc);
            let name = doc.split(' ').next().unwrap_or("x").to_string();
            Ok(serde_json::json!({"concepts":[{"name": name, "quote": doc}]}).to_string())
        }
    }

    fn setup(fail: &Cell<bool>) -> (SemanticAdapter<Echo<'_>>, SectionExtractor) {
        (
            SemanticAdapter::new(Echo { fail }, Policy::new("ws")),
            SectionExtractor::new(),
        )
    }
    fn run(
        ex: &mut SectionExtractor,
        ad: &mut SemanticAdapter<Echo<'_>>,
        md: &str,
        ctx: &str,
    ) -> (SourceBatch, UpdateReport) {
        ex.update(ad, "s", "a.md", md.as_bytes(), ctx, &Limits::default())
            .unwrap()
    }

    const DOC: &str = "# Top\n## One\nAlpha stores invoices.\n## Two\nBeta sends mail.\n## Three\nGamma audits logs.\n";

    fn concept_ids(b: &SourceBatch) -> Vec<String> {
        let mut v: Vec<String> = b
            .nodes
            .iter()
            .filter(|n| n.indexer.as_deref() == Some("semantic_adapter"))
            .map(|n| n.id.to_string())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn first_run_extracts_each_body_section_and_attaches_concepts() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        let (b, r) = run(&mut ex, &mut ad, DOC, "c");
        assert_eq!(r.model_calls, 3);
        assert_eq!(
            concept_ids(&b),
            ["concept::alpha", "concept::beta", "concept::gamma"]
        );
    }

    #[test]
    fn no_change_makes_zero_calls_and_same_graph() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        let (b1, _) = run(&mut ex, &mut ad, DOC, "c");
        let (b2, r) = run(&mut ex, &mut ad, DOC, "c");
        assert_eq!(r.model_calls, 0);
        assert!(r.reextracted.is_empty());
        assert_eq!(r.unchanged.len(), 4); // Top has an empty body but is a section
        assert_eq!(concept_ids(&b1), concept_ids(&b2));
    }

    #[test]
    fn one_section_edit_reextracts_only_that_section() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(&mut ex, &mut ad, DOC, "c");
        let edited = DOC.replace("Beta sends mail.", "Delta sends sms.");
        let (b, r) = run(&mut ex, &mut ad, &edited, "c");
        assert_eq!(r.model_calls, 1);
        assert_eq!(r.reextracted, ["top/two"]);
        assert_eq!(
            concept_ids(&b),
            ["concept::alpha", "concept::delta", "concept::gamma"]
        );
        // whitespace-only edit is not a change
        let ws = edited.replace("sends sms.", "sends   sms.  ");
        let (_, r) = run(&mut ex, &mut ad, &ws, "c");
        assert_eq!(r.model_calls, 0);
    }

    #[test]
    fn moved_section_carries_concepts_without_a_call() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        let a = "# A\n## Sub\nAlpha stores invoices.\n# B\nBeta sends mail.\n";
        run(&mut ex, &mut ad, a, "c");
        let moved = "# A\n# B\nBeta sends mail.\n## Sub\nAlpha stores invoices.\n";
        let (b, r) = run(&mut ex, &mut ad, moved, "c");
        assert_eq!(r.model_calls, 0);
        assert_eq!(r.moved, [("a/sub".to_string(), "b/sub".to_string())]);
        assert!(b
            .edges
            .iter()
            .any(|e| e.from_id.to_string() == "doc::a.md#b/sub"
                && e.to_id.to_string() == "concept::alpha"));
    }

    #[test]
    fn split_and_merge_are_reconciled_and_ungrounded_carry_is_reextracted() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(
            &mut ex,
            &mut ad,
            "# D\nAlpha stores invoices. Beta sends mail.\n",
            "c",
        );
        // split: same text, now in two sections; quotes no longer fit => carried only if grounded
        let split = "# D\nAlpha stores invoices.\n# E\nBeta sends mail.\n";
        let (_, r) = run(&mut ex, &mut ad, split, "c");
        assert_eq!(r.split, ["d"]);
        // the old whole-text quote is no longer grounded in either half: re-extract both
        assert_eq!(r.model_calls, 2);
        // merge back: the two halves' quotes are not in the merged text either
        let (_, r) = run(
            &mut ex,
            &mut ad,
            "# D\nAlpha stores invoices. Beta sends mail.\n",
            "c",
        );
        assert_eq!(r.merged, ["d"]);
        assert_eq!(
            r.model_calls, 0,
            "adapter cache serves the earlier identical text"
        );
    }

    #[test]
    fn context_change_invalidates_everything() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(&mut ex, &mut ad, DOC, "c1");
        let (_, r) = run(&mut ex, &mut ad, DOC, "c2");
        assert_eq!(r.model_calls, 3);
    }

    #[test]
    fn removed_section_disappears_from_batch_and_is_reported() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(&mut ex, &mut ad, DOC, "c");
        let gone = DOC.replace("## Two\nBeta sends mail.\n", "");
        let (b, r) = run(&mut ex, &mut ad, &gone, "c");
        assert_eq!(r.removed, ["top/two"]);
        assert_eq!(r.model_calls, 0);
        assert!(!concept_ids(&b).contains(&"concept::beta".to_string()));
    }

    #[test]
    fn failure_keeps_stale_record_reports_and_retries_next_run() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(&mut ex, &mut ad, DOC, "c");
        let edited = DOC.replace("Beta sends mail.", "Delta sends sms.");
        f.set(true);
        let (b, r) = run(&mut ex, &mut ad, &edited, "c");
        assert_eq!(r.failed.len(), 1);
        assert!(concept_ids(&b).contains(&"concept::beta".to_string())); // stale, not lost
        f.set(false);
        let (b, r) = run(&mut ex, &mut ad, &edited, "c");
        assert_eq!(r.reextracted, ["top/two"]);
        assert!(r.failed.is_empty());
        assert!(concept_ids(&b).contains(&"concept::delta".to_string()));
    }

    #[test]
    fn state_roundtrips_through_json() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(&mut ex, &mut ad, DOC, "c");
        let mut ex2 = SectionExtractor::from_json(&ex.to_json()).unwrap();
        let (mut ad2, _) = setup(&f);
        let (_, r) = run(&mut ex2, &mut ad2, DOC, "c");
        assert_eq!(r.model_calls, 0);
        assert!(SectionExtractor::from_json("not json").is_err());
    }

    #[test]
    fn duplicate_heading_insert_shifts_suffix_without_reextracting() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        run(&mut ex, &mut ad, "# N\nAlpha one.\n# N\nBeta two.\n", "c");
        // new section inserted between: second "N" becomes "n-3"
        let (_, r) = run(
            &mut ex,
            &mut ad,
            "# N\nAlpha one.\n# N\nGamma new.\n# N\nBeta two.\n",
            "c",
        );
        assert_eq!(r.model_calls, 1);
    }

    #[test]
    fn non_prose_formats_pass_through_without_calls() {
        let f = Cell::new(false);
        let (mut ad, mut ex) = setup(&f);
        let (b, r) = ex
            .update(
                &mut ad,
                "s",
                "c.json",
                br#"{"a":1}"#,
                "c",
                &Limits::default(),
            )
            .unwrap();
        assert_eq!(r.model_calls, 0);
        assert!(!b.nodes.is_empty());
    }
}
