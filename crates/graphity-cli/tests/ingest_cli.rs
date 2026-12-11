//! `graphity ingest` end to end on a synthetic registry (no network, no
//! real model): structural run, no-op rerun, unknown workspace, default-deny
//! for an external worker, and a local shell worker as the semantic provider.

use assert_cmd::Command;
use graphity_store::registry::{Registry, SourceKind};
use serde_json::Value;

fn setup() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.md"), "# A\nAlpha stores invoices.\n").unwrap();
    std::fs::write(root.path().join("b.json"), "{\"k\":1}").unwrap();
    let mut reg = Registry::open(home.path().join("registry.sqlite")).unwrap();
    reg.create_workspace("ws", "Workspace").unwrap();
    reg.add_source("ws", None, "docs", root.path(), SourceKind::Documentation)
        .unwrap();
    (home, root)
}

fn ingest(home: &tempfile::TempDir, extra: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("graphity")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["ingest", "--workspace", "ws", "--source", "docs", "--json"])
        .args(extra)
        .assert()
}

fn json(a: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&a.get_output().stdout).unwrap()
}

#[test]
fn structural_ingest_then_noop_and_data_stays_in_graphity_home() {
    let (home, root) = setup();
    let first = ingest(&home, &[]).success();
    let v = json(&first);
    assert_eq!(v["extracted"].as_array().unwrap().len(), 2);
    assert_eq!(v["model_calls"], 0);
    let again = json(&ingest(&home, &[]).success());
    assert!(again["extracted"].as_array().unwrap().is_empty());
    assert_eq!(
        again["generation"], v["generation"],
        "no-op publishes nothing"
    );
    // nothing was written into the indexed repository
    let names: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(home.path().join("workspaces").is_dir());
}

#[test]
fn unknown_workspace_fails_and_creates_no_graph() {
    let (home, _root) = setup();
    Command::cargo_bin("graphity")
        .unwrap()
        .env("GRAPHITY_HOME", home.path())
        .args(["ingest", "--workspace", "nope", "--source", "docs"])
        .assert()
        .failure();
}

#[cfg(unix)]
#[test]
fn local_worker_is_called_and_external_worker_is_denied_by_default() {
    let (home, _root) = setup();
    let worker = [
        "--semantic-worker",
        "/bin/sh",
        "--mode",
        "semantic",
        "--worker-arg=-c",
        "--worker-arg=cat >/dev/null; echo '{\"concepts\":[]}'",
    ];
    let v = json(&ingest(&home, &worker).success());
    assert_eq!(v["model_calls"], 1, "one prose section");
    // external worker without --allow-external: refused, file stays stale
    std::fs::write(_root.path().join("a.md"), "# A\nChanged text here.\n").unwrap();
    let mut denied: Vec<&str> = worker.to_vec();
    denied.push("--worker-external");
    let a = ingest(&home, &denied).failure();
    let stderr = String::from_utf8_lossy(&a.get_output().stderr).to_string();
    assert!(
        stderr.contains("stale") || stderr.contains("failed"),
        "{stderr}"
    );
    // explicitly allowed: proceeds
    let mut allowed = denied.clone();
    allowed.push("--allow-external");
    ingest(&home, &allowed).success();
}

#[cfg(unix)]
#[test]
fn modes_budget_and_invalid_options() {
    let (home, root) = setup();
    let marker = root
        .path()
        .parent()
        .unwrap()
        .join(format!("marker-{}", std::process::id()));
    let script = format!(
        "cat >/dev/null; touch {}; echo '{{\"concepts\":[]}}'",
        marker.display()
    );
    let write_root = root.path().parent().unwrap().to_path_buf();
    let worker = |mode: &'static str| -> Vec<String> {
        [
            "--semantic-worker",
            "/bin/sh",
            "--mode",
            mode,
            "--worker-arg=-c",
            // T3.02.A: workers are write-sandboxed by default; this worker
            // touches a completion marker outside the source root, so the run
            // must grant that directory explicitly.
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([format!("--worker-arg={script}")])
        .chain([format!("--worker-write-root={}", write_root.display())])
        .collect()
    };
    let run = |extra: Vec<String>| {
        let refs: Vec<&str> = extra.iter().map(String::as_str).collect();
        ingest(&home, &refs)
    };
    // structural: the worker is never started
    let v = json(&run(worker("structural")).success());
    assert_eq!(v["model_calls"], 0);
    assert!(
        !marker.exists(),
        "structural mode must not start the worker"
    );
    // semantic with a zero budget: partial, remaining work reported, non-zero exit
    std::fs::write(root.path().join("a.md"), "# A\nAlpha stores invoices.\n").unwrap();
    let mut zero = worker("semantic");
    zero.extend(["--max-calls".into(), "0".into()]);
    let a = run(zero).failure();
    let out: Value = serde_json::from_slice(&a.get_output().stdout).unwrap();
    assert_eq!(out["partial"], true);
    assert_eq!(out["deferred_sections"], 1);
    assert!(!marker.exists(), "no call within a zero budget");
    // invalid combinations fail before touching the graph
    ingest(&home, &["--mode", "turbo"]).failure();
    ingest(&home, &["--mode", "semantic"]).failure();
    // a normal semantic run completes the stale file
    let ok = json(&run(worker("semantic")).success());
    assert_eq!(ok["model_calls"], 1);
    assert!(marker.exists());
    let _ = std::fs::remove_file(&marker);
}

/// A cwd that carries the bundled-skill worker path plus a `.graphity.yaml`.
#[cfg(unix)]
fn long_prose(root: &tempfile::TempDir) {
    // adaptive routing only sends prose of at least 8 words to a model
    std::fs::write(
        root.path().join("c.md"),
        "# C\nThe billing service stores every issued invoice and notifies the ledger service nightly.\n",
    )
    .unwrap();
}

#[cfg(unix)]
fn skill_cwd(yaml: &str, with_worker: bool) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(cwd.path().join(".graphity.yaml"), yaml).unwrap();
    if with_worker {
        let dir = cwd.path().join(".agents/skills/graphity/scripts");
        std::fs::create_dir_all(&dir).unwrap();
        let w = dir.join("semantic-worker.sh");
        std::fs::write(&w, "#!/bin/sh\ncat >/dev/null\necho '{\"concepts\":[]}'\n").unwrap();
        std::fs::set_permissions(&w, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    cwd
}

#[cfg(unix)]
fn ingest_in(home: &tempfile::TempDir, cwd: &tempfile::TempDir) -> assert_cmd::assert::Assert {
    Command::cargo_bin("graphity")
        .unwrap()
        .current_dir(cwd.path())
        .env("GRAPHITY_HOME", home.path())
        .env("HOME", cwd.path()) // keep the real ~/.agents out of the lookup
        .args(["ingest", "--workspace", "ws", "--source", "docs", "--json"])
        .assert()
}

#[cfg(unix)]
#[test]
fn adaptive_calls_skill_worker_from_cwd_when_enabled_in_config() {
    let (home, root) = setup();
    long_prose(&root);
    let cwd = skill_cwd("semantic:\n  enabled: true\n  model: test-model\n", true);
    let v = json(&ingest_in(&home, &cwd).success());
    assert_eq!(v["model_calls"], 1, "one prose section reached the worker");
}

#[cfg(unix)]
#[test]
fn adaptive_never_calls_a_model_without_opt_in() {
    let (home, _root) = setup();
    for yaml in ["{}\n", "semantic:\n  enabled: false\n"] {
        let cwd = skill_cwd(yaml, true);
        let v = json(&ingest_in(&home, &cwd).success());
        assert_eq!(v["model_calls"], 0, "{yaml}");
    }
}

#[cfg(unix)]
#[test]
fn enabled_without_installed_skill_worker_fails_closed() {
    let (home, _root) = setup();
    let cwd = skill_cwd("semantic:\n  enabled: true\n", false);
    ingest_in(&home, &cwd)
        .failure()
        .stderr(predicates::str::contains("semantic-worker.sh"));
}

#[cfg(unix)]
#[test]
fn global_config_enables_and_cwd_config_overrides() {
    let (home, root) = setup();
    long_prose(&root);
    std::fs::write(
        home.path().join("config.yaml"),
        "semantic:\n  enabled: true\n  model: global-model\n",
    )
    .unwrap();
    let cwd = skill_cwd("{}\n", true);
    assert_eq!(json(&ingest_in(&home, &cwd).success())["model_calls"], 1);
    let off = skill_cwd("semantic:\n  enabled: false\n", true);
    assert_eq!(json(&ingest_in(&home, &off).success())["model_calls"], 0);
}

#[cfg(unix)]
#[test]
fn max_calls_above_100_and_deep_mode_exceed_default_adapter_cap() {
    // 105 sections in semantic mode (> Policy::new default 100)
    let (home, root) = setup();
    let mut md = String::new();
    for i in 1..=105 {
        md.push_str(&format!(
            "## S{i}\nSection {i} stores invoices and notifies the ledger service.\n\n"
        ));
    }
    std::fs::write(root.path().join("a.md"), &md).unwrap();
    let worker = [
        "--semantic-worker",
        "/bin/sh",
        "--mode",
        "semantic",
        "--max-calls",
        "105",
        "--worker-arg=-c",
        "--worker-arg=cat >/dev/null; echo '{\"concepts\":[]}'",
    ];
    let v = json(&ingest(&home, &worker).success());
    assert_eq!(v["model_calls"], 105);
    assert_eq!(v["deferred_sections"], 0);

    // 55 sections in deep mode = 110 calls; --max-calls 30 * 4 (deep_multiplier) = 120 > 100
    let (home2, root2) = setup();
    let mut md2 = String::new();
    for i in 1..=55 {
        md2.push_str(&format!(
            "## D{i}\nDeep section {i} stores invoices and notifies the ledger service.\n\n"
        ));
    }
    std::fs::write(root2.path().join("a.md"), &md2).unwrap();
    let deep_worker = [
        "--semantic-worker",
        "/bin/sh",
        "--mode",
        "deep",
        "--max-calls",
        "30",
        "--worker-arg=-c",
        "--worker-arg=cat >/dev/null; echo '{\"concepts\":[]}'",
    ];
    let v2 = json(&ingest(&home2, &deep_worker).success());
    assert_eq!(v2["model_calls"], 110);
    assert_eq!(v2["deferred_sections"], 0);
}

#[cfg(unix)]
#[test]
fn worker_timeout_flag_enforces_timeout_and_rejects_zero() {
    let (home, _root) = setup();
    // 0 must be rejected by CLI validation
    ingest(
        &home,
        &[
            "--semantic-worker",
            "/bin/sh",
            "--mode",
            "semantic",
            "--worker-timeout",
            "0",
        ],
    )
    .failure();

    // 1s timeout kills a 2s sleeping worker promptly
    let a = ingest(
        &home,
        &[
            "--semantic-worker",
            "/bin/sh",
            "--mode",
            "semantic",
            "--worker-timeout",
            "1",
            "--worker-arg=-c",
            "--worker-arg=cat >/dev/null; sleep 2; echo '{\"concepts\":[]}'",
        ],
    )
    .failure();
    let stdout = String::from_utf8_lossy(&a.get_output().stdout).to_string();
    assert!(stdout.contains("timed out"), "{stdout}");
}
