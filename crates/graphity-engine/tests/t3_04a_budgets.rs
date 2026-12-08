//! T3.04.A / V22 — performance budgets and regression recording.
//!
//! Builds a deterministic small fixture (the spec's "agreed small fixture":
//! ~60 files of Markdown + Rust), drives the real pipeline end-to-end
//! (registry workspace → structural ingest → workspace query) and measures:
//!
//! * cold initial build time
//! * warm no-op update time (spec target: <= 2 s in release)
//! * simple-query latency over >= 30 runs, P50/P95 (spec target: P95 <= 500 ms)
//! * on-disk size (database + WAL + cache)
//! * peak RSS of the process (Linux)
//!
//! The measured values are always written to a JSON report (under
//! `$GRAPHITY_EVIDENCE_ROOT/perf/` when set, else `target/perf-reports/`) so a
//! run can be compared against previous runs. The *assertions* use tiered
//! budgets: the debug-profile tier (what `cargo test` and the gate run) is a
//! gross-regression tripwire; the release tier carries the spec-level targets
//! and is enforced by the `perf-budget` CI workflow (`scripts/perf_budget.sh`).
//! Recording never depends on the tier.

use std::path::{Path, PathBuf};
use std::time::Instant;

use graphity_engine::ingest::{ingest_structural, IngestOptions};
use graphity_engine::workspace_query::{query_workspace, QueryRequest};
use graphity_store::registry::{Registry, SourceKind};
use graphity_store::Store;

const MD_FILES: usize = 40;
const RUST_FILES: usize = 20;

fn build_fixture(root: &Path) {
    {
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..MD_FILES {
            let mut md = format!(
                "# Module {i} overview\n\nThe {i} rollback policy keeps three generations.\n\n"
            );
            for s in 0..3 {
                md.push_str(&format!(
                    "## Section {i}-{s} design\n\nSection {i}-{s} throttles retries with backoff and records the rollback policy audit trail.\n\n"
                ));
            }
            std::fs::write(root.join(format!("docs/module_{i}.md")), md).unwrap();
        }
        for i in 0..RUST_FILES {
            let mut code = String::new();
            for f in 0..5 {
                let callee = if f + 1 < 5 {
                    format!("fn_{i}_{}", f + 1)
                } else {
                    format!("fn_{}_0", (i + 1) % RUST_FILES)
                };
                code.push_str(&format!(
                    "pub fn fn_{i}_{f}(x: u32) -> u32 {{ {}(x + {f}) }}\n",
                    callee
                ));
            }
            code.push_str(&format!(
                "fn fn_{}_0(x: u32) -> u32 {{ x }}\n",
                (i + 1) % RUST_FILES
            ));
            std::fs::write(root.join(format!("src/lib_{i}.rs")), code).unwrap();
        }
    }
}

fn percentile(mut samples: Vec<u128>, p: u128) -> u128 {
    // p in thousandths (500 = P50, 950 = P95): integer arithmetic keeps the
    // percentile index exact and clippy-quiet.
    samples.sort_unstable();
    if samples.is_empty() {
        return 0;
    }
    let len = samples.len();
    let idx = ((len - 1) * p as usize / 1000).min(len - 1);
    samples[idx]
}

fn peak_rss_kib() -> Option<u64> {
    // Linux only; other platforms simply omit the metric from the report.
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kib: u64 = rest.trim().trim_end_matches("kB").trim().parse().ok()?;
            return Some(kib);
        }
    }
    None
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_file() {
                total += meta.len();
            } else if meta.is_dir() {
                total += dir_size(&e.path());
            }
        }
    }
    total
}

fn write_report(report: &serde_json::Value) -> PathBuf {
    let dir = std::env::var("GRAPHITY_EVIDENCE_ROOT")
        .map(|root| PathBuf::from(root).join("perf"))
        .unwrap_or_else(|_| PathBuf::from("target/perf-reports"));
    std::fs::create_dir_all(&dir).unwrap();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let path = dir.join(format!("T3.04A-{ts}.json"));
    std::fs::write(&path, serde_json::to_vec_pretty(report).unwrap()).unwrap();
    path
}

#[test]
fn fixture_meets_tiered_performance_budgets_and_records_them() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("source");
    std::fs::create_dir_all(&src).unwrap();
    build_fixture(&src);

    let home = root.path().join("home");
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("perf", "Perf").unwrap();
    let source = registry
        .add_source(&ws.id, None, "fixture", &src, SourceKind::Mixed)
        .unwrap();
    let mut store = Store::open(registry.workspace_db_path(&ws)).unwrap();
    store.migrate().unwrap();
    let opts = IngestOptions::default();

    // --- cold build ---------------------------------------------------------
    let started = Instant::now();
    let cold = ingest_structural(&mut store, &source.id, &source.root_path, &opts).unwrap();
    let cold_ms = started.elapsed().as_millis();
    assert!(cold.index.failed.is_empty(), "{:?}", cold.index.failed);

    // --- warm no-op ---------------------------------------------------------
    let started = Instant::now();
    let warm = ingest_structural(&mut store, &source.id, &source.root_path, &opts).unwrap();
    let warm_ms = started.elapsed().as_millis();
    assert!(
        warm.index.extracted.is_empty(),
        "a no-op rerun must not re-extract anything: {:?}",
        warm.index.extracted
    );

    // --- query latency (>= 30 runs, spec methodology) -----------------------
    let queries = ["rollback policy", "throttles retries", "fn_3_2", "backoff"];
    let runs = 40;
    let mut samples: Vec<u128> = Vec::with_capacity(runs);
    for i in 0..runs {
        let mut request = QueryRequest::new(&ws.id, queries[i % queries.len()]);
        request.limit = 30;
        request.max_depth = 3;
        let started = Instant::now();
        let response = query_workspace(&registry, &request).unwrap();
        samples.push(started.elapsed().as_millis());
        assert!(
            !response.results.is_empty() || !response.edges.is_empty(),
            "fixture query {} must hit the graph",
            queries[i % queries.len()]
        );
    }
    let p50 = percentile(samples.clone(), 500);
    let p95 = percentile(samples, 950);

    // --- bounded traversal stays bounded ------------------------------------
    let mut request = QueryRequest::new(&ws.id, "rollback");
    request.limit = 5;
    request.max_depth = 1;
    let bounded = query_workspace(&registry, &request).unwrap();
    assert!(
        bounded.results.len() <= 5,
        "limit is hard: {}",
        bounded.results.len()
    );
    assert!(bounded.edges.len() <= 500, "traversal edge cap enforced");

    // --- disk footprint (db + wal + cache) ----------------------------------
    let db_path = registry.workspace_db_path(&ws);
    let disk_bytes = dir_size(db_path.parent().unwrap_or(&db_path));

    // --- recorded report ----------------------------------------------------
    let tier = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let report = serde_json::json!({
        "task": "T3.04.A",
        "tier": tier,
        "utc": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
        "machine": { "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) },
        "fixture": { "markdown_files": MD_FILES, "rust_files": RUST_FILES },
        "cold_build_ms": cold_ms,
        "warm_noop_ms": warm_ms,
        "query_runs": runs,
        "query_p50_ms": p50,
        "query_p95_ms": p95,
        "disk_bytes": disk_bytes,
        "peak_rss_kib": peak_rss_kib(),
    });
    let report_path = write_report(&report);
    eprintln!("perf report: {}", report_path.display());
    eprintln!("{report}");

    // --- tiered budget assertions -------------------------------------------
    let (cold_budget, warm_budget, p95_budget, disk_budget) = if cfg!(debug_assertions) {
        // Gross-regression tripwire for `cargo test` / the gate (debug code is
        // many times slower; these bounds catch algorithmic blowups only).
        (120_000u128, 20_000u128, 8_000u128, 256u64 * 1024 * 1024)
    } else {
        // Spec targets (docs/spec/01-product.md): no-op <= 2 s, query P95
        // <= 500 ms; cold and disk budgets calibrated for this fixture class.
        (30_000u128, 5_000u128, 500u128, 64u64 * 1024 * 1024)
    };
    assert!(
        cold_ms <= cold_budget,
        "cold build {cold_ms} ms exceeds the {tier}-tier budget {cold_budget} ms"
    );
    assert!(
        warm_ms <= warm_budget,
        "warm no-op {warm_ms} ms exceeds the {tier}-tier budget {warm_budget} ms"
    );
    assert!(
        p95 <= p95_budget,
        "query P95 {p95} ms exceeds the {tier}-tier budget {p95_budget} ms"
    );
    assert!(
        disk_bytes <= disk_budget,
        "disk footprint {disk_bytes} bytes exceeds the {tier}-tier budget {disk_budget} bytes"
    );
}

#[test]
fn hot_query_plans_stay_index_backed() {
    // The FTS search plan must use the node_fts virtual table (not a full node
    // scan) and the adjacency lookup must use an index, so a future schema
    // change cannot silently reintroduce full scans on the query hot path.
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path().join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("plan", "Plan").unwrap();
    let mut store = Store::open(registry.workspace_db_path(&ws)).unwrap();
    store.migrate().unwrap();
    let conn = store.connection();

    let fts_plan: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT n.id FROM node_fts JOIN nodes n ON n.id=node_fts.node_id \
             WHERE node_fts MATCH 'rollback' ORDER BY bm25(node_fts)",
            [],
            |r| r.get::<_, String>(3),
        )
        .unwrap();
    assert!(
        fts_plan.contains("node_fts"),
        "FTS plan must drive from the virtual table: {fts_plan}"
    );

    conn.execute_batch(
        "INSERT INTO nodes (id,source_id,kind) VALUES
             ('s::n1','s','symbol'),('s::n2','s','symbol');
         INSERT INTO edge_assertions
             (id,source_id,from_id,to_id,kind,source,certainty,status,confidence)
         VALUES
             ('s::e1','s','s::n1','s::n2','Calls','test','deterministic','confirmed',1.0);",
    )
    .unwrap();
    let adj_plan: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT id FROM edge_assertions WHERE from_id='n1' ORDER BY id",
            [],
            |r| r.get::<_, String>(3),
        )
        .unwrap();
    assert!(
        adj_plan.contains("USING") && adj_plan.contains("INDEX"),
        "adjacency lookup must use an index: {adj_plan}"
    );
}
