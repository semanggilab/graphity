//! Wires scan → incremental store → structured extraction (→ semantic adapter
//! with section-level reuse) into one repeatable ingest for a registered source.
//!
//! Safety properties: the scanner is confined to the root and never follows
//! symlinks; file bytes are re-hashed at extraction time and a file that changed
//! since the scan fails (dirty journal, retried) instead of committing a
//! mismatched hash; section state and semantic cache are persisted only after
//! the store commit succeeded; one writer per workspace via the store lock.
//! Source files use the existing tree-sitter scanners through file-scoped batches;
//! the legacy repository-wide indexers are not part of this path.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use graphity_store::{IndexReport, SourceBatch, Store};

use crate::section_incremental::SectionExtractor;
use crate::semantic_adapter::{SectionAnalyzer, PROMPT_VERSION, SCHEMA_VERSION};
use crate::source_scan::{scan_source, ScanOptions};
use crate::structured_extract::{content_hash, extract, Limits};

const EXTRACTOR_VERSION: &str = "structured-4-code-1-office-1-media-1";
const CACHE_LOAD_LIMIT: usize = 5000;

#[derive(Debug, Clone)]
pub struct IngestOptions {
    pub scan: ScanOptions,
    pub limits: Limits,
    pub office: crate::office_extract::OfficeLimits,
    /// Opt-in OCR for PDF pages without a text layer (off by default).
    pub ocr: crate::office_extract::OcrHandle,
    pub media: crate::media_extract::MediaLimits,
    /// Vision/transcription worker and the explicit consent to use it.
    pub media_policy: crate::media_extract::MediaPolicy,
    /// Max media files sent to the worker per run; the rest stay stale.
    pub max_media_calls: usize,
    /// Worker threads for extraction (0 = automatic: `GRAPHITY_JOBS` or the
    /// number of CPUs).
    pub jobs: usize,
}

/// Resolve the effective extraction thread count (always >= 1).
pub fn effective_jobs(requested: usize) -> usize {
    if requested > 0 {
        return requested;
    }
    std::env::var("GRAPHITY_JOBS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .or_else(|| std::thread::available_parallelism().ok().map(|n| n.get()))
        .unwrap_or(1)
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            scan: ScanOptions::default(),
            limits: Limits::default(),
            office: crate::office_extract::OfficeLimits::default(),
            ocr: crate::office_extract::OcrHandle::default(),
            media: crate::media_extract::MediaLimits::default(),
            media_policy: crate::media_extract::MediaPolicy::default(),
            max_media_calls: 20,
            jobs: 0,
        }
    }
}

#[derive(Debug, Default)]
pub struct IngestReport {
    pub scanned: usize,
    pub hashed: usize,
    pub reused: usize,
    pub skipped: Vec<(String, String)>,
    pub index: IndexReport,
    pub model_calls: usize,
    pub rejected: usize,
    /// Sections the routing policy kept away from any model.
    pub skipped_sections: usize,
    /// Changed or new sections routed to a model; unchanged, moved, split,
    /// merged and policy-skipped sections are not counted.
    pub analyzed_sections: usize,
    /// Sections left for a later run because a budget ran out (the file stays
    /// stale in the dirty journal: the result is partial, never "complete").
    pub deferred_sections: usize,
    /// Media files sent to the vision/transcription worker in this run.
    pub media_calls: usize,
}

/// Turns one file's bytes into a batch (errors are per-file, never fatal).
type Builder<'a> = dyn FnMut(&str, &[u8]) -> Result<SourceBatch, String> + 'a;

/// Thread-safe builder run on the extraction pool. Returns `None` for a file
/// that needs the stateful serial builder (e.g. a section sent to a model).
type ParBuilder<'a> = dyn Fn(&str, &[u8]) -> Option<Result<SourceBatch, String>> + Sync + 'a;

fn read_checked(root: &Path, rel: &str, max: u64, expected_hash: &str) -> Result<Vec<u8>, String> {
    if rel.split('/').any(|c| c == ".." || c.is_empty()) {
        return Err("unsafe relative path".into());
    }
    let full = root.join(rel);
    let meta = std::fs::symlink_metadata(&full).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file (symlink or special)".into());
    }
    let mut buf = Vec::new();
    std::fs::File::open(&full)
        .and_then(|f| f.take(max + 1).read_to_end(&mut buf))
        .map_err(|e| e.to_string())?;
    if content_hash(&buf) != expected_hash {
        return Err("file changed since scan; will retry".into());
    }
    Ok(buf)
}

fn run(
    store: &mut Store,
    source_id: &str,
    root: &Path,
    opts: &IngestOptions,
    fingerprint: &str,
    par: &ParBuilder<'_>,
    serial: &mut Builder<'_>,
) -> Result<IngestReport> {
    let revision_before = crate::source_revision::observe(root);
    let hints = store.stat_hints(source_id)?;
    let scan = scan_source(root, fingerprint, &hints, &opts.scan)
        .with_context(|| format!("scanning {}", root.display()))?;
    let canon = root.canonicalize()?;
    let hashes: std::collections::BTreeMap<String, String> = scan
        .files
        .iter()
        .map(|f| (f.relative_path.clone(), f.content_hash.clone()))
        .collect();
    let scan_opts = &opts.scan;
    let read = |p: &str| -> Result<Vec<u8>, String> {
        let expected = hashes.get(p).ok_or("path not in scan")?;
        read_checked(&canon, p, scan_opts.limit_for(p), expected)
    };
    let jobs = effective_jobs(opts.jobs);
    let mut index =
        store.index_incremental_with(source_id, &scan.files, fingerprint, &mut |paths| {
            use rayon::prelude::*;
            let work = |p: &String| -> Option<Result<SourceBatch, String>> {
                let bytes = match read(p) {
                    Ok(b) => b,
                    Err(e) => return Some(Err(e)),
                };
                // A panicking extractor fails that file only, never the whole run.
                let caught =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| par(p, &bytes)));
                caught.unwrap_or_else(|_| Some(Err("extractor panicked on this file".into())))
            };
            let mut out: Vec<Option<Result<SourceBatch, String>>> =
                match rayon::ThreadPoolBuilder::new().num_threads(jobs).build() {
                    Ok(pool) if jobs > 1 => pool.install(|| paths.par_iter().map(work).collect()),
                    _ => paths.iter().map(work).collect(),
                };
            // Files that need the stateful builder run here, in path order.
            for (p, slot) in paths.iter().zip(out.iter_mut()) {
                if slot.is_none() {
                    *slot = Some(read(p).and_then(|bytes| serial(p, &bytes)));
                }
            }
            out.into_iter()
                .map(|o| o.unwrap_or_else(|| Err("no result".into())))
                .collect()
        })?;
    let revision_after = crate::source_revision::observe(root);
    let stable_revision = if revision_before == revision_after && index.failed.is_empty() {
        revision_after
            .map(|revision| serde_json::to_string(&revision))
            .transpose()?
    } else {
        None
    };
    store.set_source_revision(source_id, stable_revision.as_deref())?;
    index.generation = store.current_generation()?;
    Ok(IngestReport {
        scanned: scan.files.len(),
        hashed: scan.hashed,
        reused: scan.reused,
        skipped: scan.skipped,
        index,
        model_calls: 0,
        rejected: 0,
        skipped_sections: 0,
        analyzed_sections: 0,
        deferred_sections: 0,
        media_calls: 0,
    })
}

/// Builds a media file's batch, enforcing the per-run worker-call budget: when
/// it is exhausted the file fails (stays stale, retried next run) instead of
/// silently dropping the analysis.
fn media_batch(
    source_id: &str,
    p: &str,
    bytes: &[u8],
    opts: &IngestOptions,
    calls: &std::sync::atomic::AtomicUsize,
    allow_worker: bool,
) -> Result<SourceBatch, String> {
    // Structural ingest never calls a model/worker, whatever the options carry.
    let none = crate::media_extract::MediaPolicy::default();
    let policy = if allow_worker {
        &opts.media_policy
    } else {
        &none
    };
    let analysing = policy.worker.is_some() && policy.consent;
    if analysing && calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= opts.max_media_calls
    {
        calls.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        return Err(format!(
            "partial: media-call budget ({}) exhausted; file stays stale",
            opts.max_media_calls
        ));
    }
    crate::media_extract::extract(source_id, p, bytes, &opts.limits, &opts.media, policy)
        .map_err(|e| e.to_string())
}

/// Structural-only ingest (no model calls, ever). A configured media worker is
/// ignored here by design; see [`ingest_structural_media`].
pub fn ingest_structural(
    store: &mut Store,
    source_id: &str,
    root: &Path,
    opts: &IngestOptions,
) -> Result<IngestReport> {
    structural_impl(store, source_id, root, opts, false)
}

/// Structural ingest that additionally runs the consented, opt-in media
/// vision/transcription worker (`opts.media_policy`). Callers must only use it
/// for non-structural modes; text sections still never reach a model.
pub fn ingest_structural_media(
    store: &mut Store,
    source_id: &str,
    root: &Path,
    opts: &IngestOptions,
) -> Result<IngestReport> {
    structural_impl(store, source_id, root, opts, true)
}

fn structural_impl(
    store: &mut Store,
    source_id: &str,
    root: &Path,
    opts: &IngestOptions,
    allow_worker: bool,
) -> Result<IngestReport> {
    let none = crate::media_extract::MediaPolicy::default();
    let policy_fp = if allow_worker {
        &opts.media_policy
    } else {
        &none
    }
    .fingerprint();
    let fp = format!(
        "{EXTRACTOR_VERSION}|{:?}|{:?}|{}|{:?}|{}",
        opts.limits,
        opts.office,
        opts.ocr.fingerprint(),
        opts.media,
        policy_fp
    );
    let limits = opts.limits;
    let (office, ocr) = (opts.office, opts.ocr.clone());
    let media_calls = std::sync::atomic::AtomicUsize::new(0);
    let mut report = run(
        store,
        source_id,
        root,
        opts,
        &fp,
        &|p, bytes| {
            Some(if crate::media_extract::supports(p) {
                media_batch(source_id, p, bytes, opts, &media_calls, allow_worker)
            } else if crate::office_extract::supports(p) {
                crate::office_extract::extract(
                    source_id,
                    p,
                    bytes,
                    &limits,
                    &office,
                    ocr.0.as_deref(),
                )
                .map_err(|e| e.to_string())
            } else if crate::code_extract::supports(p) {
                crate::code_extract::extract(source_id, p, bytes, &limits)
                    .map_err(|e| e.to_string())
            } else {
                extract(source_id, p, bytes, &limits).map_err(|e| e.to_string())
            })
        },
        &mut |_, _| Err("structural ingest has no serial builder".into()),
    )?;
    report.media_calls = media_calls.load(std::sync::atomic::Ordering::SeqCst);
    Ok(report)
}

/// Structural + semantic ingest. Unchanged sections reuse stored concepts; the
/// adapter cache and section state persist in the store after a successful commit.
pub fn ingest_semantic<A: SectionAnalyzer>(
    store: &mut Store,
    source_id: &str,
    root: &Path,
    opts: &IngestOptions,
    adapter: &mut A,
    context: &str,
) -> Result<IngestReport> {
    let state_key = format!("state::section::{source_id}");
    let mut sections = match store.cache_get(&state_key)? {
        Some(json) => SectionExtractor::from_json(&json).unwrap_or_default(),
        None => SectionExtractor::new(),
    };
    adapter.import_cache(store.cache_load(CACHE_LOAD_LIMIT)?);
    let (provider, model) = adapter.provider_info();
    let fp = format!(
        "{EXTRACTOR_VERSION}|{:?}|{:?}|{}|{:?}|{}|sem-claims-1:{PROMPT_VERSION}:{SCHEMA_VERSION}:{provider}:{model}:{context}",
        opts.limits,
        opts.office,
        opts.ocr.fingerprint(),
        opts.media,
        opts.media_policy.fingerprint()
    );
    let limits = opts.limits;
    let (office, ocr) = (opts.office, opts.ocr.clone());
    let media_calls = std::sync::atomic::AtomicUsize::new(0);
    let before = adapter.calls();
    let mut rejected = 0usize;
    let mut skipped = 0usize;
    let mut analyzed = 0usize;
    let mut deferred = 0usize;
    let mut report = run(
        store,
        source_id,
        root,
        opts,
        &fp,
        // Media, Office and code files never reach the adapter: extract them
        // in parallel. Text sections (model calls, shared adapter/section
        // state) go through the serial builder below.
        &|p, bytes| {
            if crate::media_extract::supports(p) {
                return Some(media_batch(source_id, p, bytes, opts, &media_calls, true));
            }
            if crate::office_extract::supports(p) {
                // PDF/Office containers are structural-only: no section text is sent
                // to a model in this release (see docs/graphity-office-media.md).
                return Some(
                    crate::office_extract::extract(
                        source_id,
                        p,
                        bytes,
                        &limits,
                        &office,
                        ocr.0.as_deref(),
                    )
                    .map_err(|e| e.to_string()),
                );
            }
            if crate::code_extract::supports(p) {
                return Some(
                    crate::code_extract::extract(source_id, p, bytes, &limits)
                        .map_err(|e| e.to_string()),
                );
            }
            None
        },
        &mut |p, bytes| {
            let (batch, r) = sections
                .update(adapter, source_id, p, bytes, context, &limits)
                .map_err(|e| e.to_string())?;
            rejected += r.rejected;
            skipped += r.skipped.len();
            analyzed += r.reextracted.len();
            if !r.deferred.is_empty() {
                deferred += r.deferred.len();
                return Err(format!(
                    "partial: {} section(s) deferred, budget exhausted ({})",
                    r.deferred.len(),
                    r.deferred.join(", ")
                ));
            }
            if let Some((sec, why)) = r.failed.first() {
                // Keep the file dirty so the failed section is retried, but the
                // batch (with stale concepts) is not committed this round.
                return Err(format!(
                    "semantic extraction failed for section {sec}: {why}"
                ));
            }
            Ok(batch)
        },
    )?;
    for p in &report.index.removed {
        sections.forget(source_id, p);
    }
    store.cache_put(&state_key, &sections.to_json())?;
    for (k, v) in adapter.take_new_cache_entries() {
        store.cache_put(&k, &v)?;
    }
    report.media_calls = media_calls.load(std::sync::atomic::Ordering::SeqCst);
    report.model_calls = adapter.calls() - before;
    report.rejected = rejected;
    report.skipped_sections = skipped;
    report.analyzed_sections = analyzed;
    report.deferred_sections = deferred;
    Ok(report)
}

/// Root-relative directories of this source that belong to other registered
/// sources in the workspace (submodules, nested checkouts, revision views).
/// Pass the result as `IngestOptions.scan.exclude_dirs`.
pub fn nested_exclusions(
    registry: &graphity_store::registry::Registry,
    workspace: &str,
    source: &graphity_store::registry::Source,
) -> anyhow::Result<Vec<String>> {
    Ok(registry
        .nested_roots(workspace, &source.id)?
        .into_iter()
        .filter_map(|p| {
            p.strip_prefix(&source.root_path)
                .ok()
                .map(|r| r.to_string_lossy().into_owned())
        })
        .filter(|r| !r.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_adapter::{Policy, ProviderError, SemanticAdapter, SemanticProvider};
    use std::time::Duration;

    const S: &str = "11111111-1111-4111-8111-111111111111";

    fn store(dir: &Path) -> Store {
        let mut s = Store::open(dir.join("g.sqlite")).unwrap();
        s.migrate().unwrap();
        s
    }
    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    fn count(s: &Store, table: &str) -> i64 {
        s.connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn structural_ingest_is_incremental_and_noop_does_nothing() {
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write(r.path(), "a.md", "# A\nalpha\n");
        write(r.path(), "docs/b.md", "# B\nbeta\n");
        write(r.path(), "c.json", "{\"k\":1}");
        let mut s = store(d.path());
        let o = IngestOptions::default();
        let one = ingest_structural(&mut s, S, r.path(), &o).unwrap();
        assert_eq!(one.index.extracted.len(), 3);
        let g = s.current_generation().unwrap();
        let two = ingest_structural(&mut s, S, r.path(), &o).unwrap();
        assert!(two.index.extracted.is_empty());
        assert_eq!(
            s.current_generation().unwrap(),
            g,
            "no-op publishes nothing"
        );
        // one edit, one delete
        write(r.path(), "a.md", "# A\nalpha changed\n");
        std::fs::remove_file(r.path().join("c.json")).unwrap();
        let three = ingest_structural(&mut s, S, r.path(), &o).unwrap();
        assert_eq!(three.index.extracted, ["a.md"]);
        assert_eq!(three.index.removed, ["c.json"]);
        assert_eq!(s.current_generation().unwrap(), g + 1);
    }

    #[test]
    fn stat_hint_skips_rehash_only_when_safe() {
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write(r.path(), "a.md", "# A\naaaa\n");
        let mut s = store(d.path());
        let mut o = IngestOptions::default();
        o.scan.racy_margin_ns = 0; // trust immediately (test of the reuse path)
        ingest_structural(&mut s, S, r.path(), &o).unwrap();
        let again = ingest_structural(&mut s, S, r.path(), &o).unwrap();
        assert_eq!((again.reused, again.hashed), (1, 0));
        // racy guard: same size + same mtime, different bytes, default margin
        let mtime = std::fs::metadata(r.path().join("a.md"))
            .unwrap()
            .modified()
            .unwrap();
        write(r.path(), "a.md", "# A\nbbbb\n");
        std::fs::File::options()
            .write(true)
            .open(r.path().join("a.md"))
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let safe = IngestOptions::default();
        let r2 = ingest_structural(&mut s, S, r.path(), &safe).unwrap();
        assert_eq!(
            r2.hashed, 1,
            "fresh mtime is inside the racy window: re-hash"
        );
        assert_eq!(
            r2.index.extracted,
            ["a.md"],
            "same-size same-mtime edit is still detected"
        );
    }

    #[test]
    fn scanner_is_confined_and_bounded() {
        let (d, r, out) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        write(out.path(), "secret.md", "# secret\nTOPSECRET\n");
        write(r.path(), "ok.md", "# ok\nfine\n");
        write(r.path(), "big.md", &"x".repeat(5000));
        write(r.path(), ".git/hidden.md", "# h\n");
        write(r.path(), "bin.dat", "ignored");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(out.path().join("secret.md"), r.path().join("link.md"))
                .unwrap();
            std::os::unix::fs::symlink(out.path(), r.path().join("linkdir")).unwrap();
        }
        let mut s = store(d.path());
        let mut o = IngestOptions::default();
        o.scan.max_file_bytes = 1000;
        let rep = ingest_structural(&mut s, S, r.path(), &o).unwrap();
        assert_eq!(rep.index.extracted, ["ok.md"]);
        let reasons: Vec<&str> = rep.skipped.iter().map(|x| x.1.as_str()).collect();
        assert!(reasons.contains(&"file too large"));
        #[cfg(unix)]
        assert!(reasons.iter().any(|x| x.contains("symlink")));
        let bodies: i64 = s
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM node_fts WHERE body LIKE '%topsecret%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bodies, 0, "nothing outside the root is read");
    }

    #[test]
    fn changed_since_scan_is_refused_and_unsafe_paths_rejected() {
        let r = tempfile::tempdir().unwrap();
        write(r.path(), "a.md", "# A\nnew\n");
        let err = read_checked(r.path(), "a.md", 1000, "deadbeef").unwrap_err();
        assert!(err.contains("changed since scan"));
        assert!(read_checked(r.path(), "../x.md", 1000, "h").is_err());
        assert!(read_checked(r.path(), "a//b.md", 1000, "h").is_err());
        let good = content_hash(b"# A\nnew\n");
        assert!(read_checked(r.path(), "a.md", 1000, &good).is_ok());
    }

    #[test]
    fn a_second_writer_is_refused_without_touching_the_graph() {
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write(r.path(), "a.md", "# A\nalpha\n");
        let mut s = store(d.path());
        s.set_writer_wait(Duration::from_millis(100));
        let _held = graphity_store::WriterLock::try_acquire(&d.path().join("g.sqlite")).unwrap();
        let err = ingest_structural(&mut s, S, r.path(), &IngestOptions::default()).unwrap_err();
        assert!(
            format!("{err:#}").to_lowercase().contains("writer"),
            "{err:#}"
        );
        assert_eq!(count(&s, "nodes"), 0);
    }

    #[test]
    fn parallel_extraction_gives_the_same_graph_as_serial() {
        let r = tempfile::tempdir().unwrap();
        for i in 0..40 {
            write(
                r.path(),
                &format!("d{}/n{i}.md", i % 5),
                &format!("# T{i}\nbody {i}\n## S\nmore {i}\n"),
            );
        }
        let run_with = |jobs: usize| {
            let d = tempfile::tempdir().unwrap();
            let mut s = store(d.path());
            let o = IngestOptions {
                jobs,
                ..IngestOptions::default()
            };
            let rep = ingest_structural(&mut s, S, r.path(), &o).unwrap();
            assert!(rep.index.failed.is_empty(), "{:?}", rep.index.failed);
            (
                count(&s, "nodes"),
                count(&s, "edge_assertions"),
                rep.index.extracted.len(),
            )
        };
        let serial = run_with(1);
        assert!(serial.0 > 40);
        assert_eq!(serial, run_with(4));
    }

    struct Echo;
    impl SemanticProvider for Echo {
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
            let doc = p
                .split("<<<DOCUMENT\n")
                .nth(1)
                .and_then(|r| r.split("\nDOCUMENT>>>").next())
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let name = doc.split(' ').next().unwrap_or("x").to_string();
            Ok(serde_json::json!({"concepts":[{"name": name, "quote": doc}]}).to_string())
        }
    }

    #[test]
    fn semantic_ingest_persists_state_and_cache_across_runs() {
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write(
            r.path(),
            "a.md",
            "# T\n## One\nAlpha stores invoices.\n## Two\nBeta sends mail.\n",
        );
        let o = IngestOptions::default();
        let new_adapter = || SemanticAdapter::new(Echo, Policy::new("ws"));
        {
            let mut s = store(d.path());
            let rep = ingest_semantic(&mut s, S, r.path(), &o, &mut new_adapter(), "ctx").unwrap();
            assert_eq!(rep.model_calls, 2);
            assert!(count(&s, "nodes") >= 5);
            let state = s.cache_get(&format!("state::section::{S}")).unwrap();
            assert!(state.is_some_and(|j| SectionExtractor::from_json(&j).is_ok()));
            assert!(
                count(&s, "semantic_cache") >= 3,
                "adapter cache + state persisted"
            );
        }
        // new process: fresh adapter, reopened store; edit one section only
        write(
            r.path(),
            "a.md",
            "# T\n## One\nAlpha stores invoices.\n## Two\nDelta sends sms.\n",
        );
        {
            let mut s = store(d.path());
            let rep = ingest_semantic(&mut s, S, r.path(), &o, &mut new_adapter(), "ctx").unwrap();
            assert_eq!(rep.index.extracted, ["a.md"]);
            assert_eq!(
                rep.model_calls, 1,
                "only the edited section is re-extracted"
            );
        }
        // wipe section state: persisted adapter cache still prevents model calls
        {
            let mut s = store(d.path());
            s.cache_put(&format!("state::section::{S}"), "{}").unwrap();
            write(
                r.path(),
                "a.md",
                "# T\n## One\nAlpha stores invoices.\n## Two\nDelta sends sms.\n\n",
            );
            let rep = ingest_semantic(&mut s, S, r.path(), &o, &mut new_adapter(), "ctx").unwrap();
            assert_eq!(rep.index.extracted, ["a.md"]);
            assert_eq!(rep.model_calls, 0, "persistent cache hit");
        }
    }

    #[test]
    fn semantic_failure_keeps_file_dirty_and_retries() {
        struct Down;
        impl SemanticProvider for Down {
            fn id(&self) -> &str {
                "down"
            }
            fn model(&self) -> &str {
                "m"
            }
            fn is_external(&self) -> bool {
                false
            }
            fn complete(&self, _: &str, _: Duration) -> Result<String, ProviderError> {
                Err(ProviderError::Failed("offline".into()))
            }
        }
        let (d, r) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write(r.path(), "a.md", "# T\nAlpha stores invoices.\n");
        let mut s = store(d.path());
        let o = IngestOptions::default();
        let rep = ingest_semantic(
            &mut s,
            S,
            r.path(),
            &o,
            &mut SemanticAdapter::new(Down, Policy::new("ws")),
            "c",
        )
        .unwrap();
        assert_eq!(rep.index.failed.len(), 1);
        assert_eq!(count(&s, "dirty_journal"), 1);
        let rep = ingest_semantic(
            &mut s,
            S,
            r.path(),
            &o,
            &mut SemanticAdapter::new(Echo, Policy::new("ws")),
            "c",
        )
        .unwrap();
        assert!(rep.index.failed.is_empty());
        assert_eq!(rep.index.extracted, ["a.md"]);
        assert_eq!(count(&s, "dirty_journal"), 0);
    }
}
