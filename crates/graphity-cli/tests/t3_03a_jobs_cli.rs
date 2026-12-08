//! T3.03.A / V21 — CLI observability surfaces: `graphity jobs`, `graphity
//! audit`, and `graphity backup --retention`.

use std::path::Path;

use assert_cmd::Command as AssertCommand;
use graphity_store::job_metrics::{finish_index_job, JobStatus};
use graphity_store::registry::Registry;
use graphity_store::Store;

fn graphity() -> AssertCommand {
    AssertCommand::cargo_bin("graphity").unwrap()
}

fn init_repo(root: &Path) {
    graphity().current_dir(root).arg("init").assert().success();
}

fn repo_db(root: &Path) -> std::path::PathBuf {
    graphity_engine::config::storage_path_for_repo(root).unwrap()
}

#[test]
fn jobs_lists_complete_runs_and_a_failure_without_content() {
    let root = tempfile::tempdir().unwrap();
    init_repo(root.path());
    std::fs::write(root.path().join("README.md"), "# demo\nhello\n").unwrap();
    graphity()
        .current_dir(root.path())
        .arg("index")
        .assert()
        .success();

    // A rolled-back run must still be recorded: sabotage a table the next
    // index needs mid-flight (after the job row was opened), so the bulk
    // transaction fails. The engine-level wiring records the failure even
    // though the ingest itself rolled back.
    let db = repo_db(root.path());
    {
        let store = Store::open(&db).unwrap();
        store
            .connection()
            .execute_batch("DROP TABLE nodes")
            .unwrap();
    }
    graphity()
        .current_dir(root.path())
        .arg("index")
        .assert()
        .failure();

    let json = graphity()
        .current_dir(root.path())
        .args(["jobs", "--json", "--limit", "10"])
        .output()
        .unwrap();
    assert!(json.status.success());
    let stdout = String::from_utf8_lossy(&json.stdout);
    assert!(stdout.contains("\"complete\""), "{stdout}");
    assert!(stdout.contains("\"failed\""), "{stdout}");
    assert!(
        stdout.to_lowercase().contains("nodes") || stdout.to_lowercase().contains("table"),
        "the failed job names the failure class: {stdout}"
    );
    assert!(
        !stdout.contains("hello") && !stdout.contains("# demo"),
        "job metrics must not carry file content: {stdout}"
    );

    // Human output surfaces the failure class too.
    let text = graphity()
        .current_dir(root.path())
        .args(["jobs"])
        .output()
        .unwrap();
    assert!(text.status.success());
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("failed"), "{text}");
    assert!(text.contains("manual"), "{text}");
}

#[test]
fn audit_lists_registry_operations() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("ops", "Ops").unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();

    let json = graphity()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .args(["audit", "--json"])
        .output()
        .unwrap();
    assert!(
        json.status.success(),
        "{}",
        String::from_utf8_lossy(&json.stderr)
    );
    let stdout = String::from_utf8_lossy(&json.stdout);
    assert!(stdout.contains("workspace.create"), "{stdout}");
    assert!(stdout.contains(&ws.id), "{stdout}");

    let text = graphity()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .arg("audit")
        .output()
        .unwrap();
    assert!(text.status.success());
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("workspace.create"), "{text}");
}

#[test]
fn backup_retention_prunes_old_bundles_but_keeps_the_newest() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let mut registry = Registry::open(home.join("registry.sqlite")).unwrap();
    let ws = registry.create_workspace("pool", "Pool").unwrap();
    let mut graph = Store::open(registry.workspace_db_path(&ws)).unwrap();
    graph.migrate().unwrap();

    let pool = root.path().join("pool");
    std::fs::create_dir_all(&pool).unwrap();
    let b1 = pool.join("b1");
    graphity()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .args(["backup", "--workspace", "pool", "--retention", "2"])
        .arg(&b1)
        .assert()
        .success();
    std::thread::sleep(std::time::Duration::from_millis(80));
    let b2 = pool.join("b2");
    graphity()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .args(["backup", "--workspace", "pool", "--retention", "2"])
        .arg(&b2)
        .assert()
        .success();
    std::thread::sleep(std::time::Duration::from_millis(80));
    let b3 = pool.join("b3");
    graphity()
        .current_dir(root.path())
        .env("GRAPHITY_HOME", &home)
        .args(["backup", "--workspace", "pool", "--retention", "2"])
        .arg(&b3)
        .assert()
        .success();

    assert!(!b1.exists(), "oldest bundle pruned by --retention 2");
    assert!(b2.is_dir() && b3.is_dir(), "newest two bundles survive");
}

#[test]
fn failed_jobs_can_be_found_through_the_jobs_command() {
    // The on-call question "did the last index fail?" is answered by
    // `graphity jobs` showing the failed entry first-class (newest first).
    let root = tempfile::tempdir().unwrap();
    init_repo(root.path());
    let db = repo_db(root.path());
    let id = graphity_store::job_metrics::begin_index_job(&db, "scheduled").unwrap();
    finish_index_job(&db, &id, JobStatus::Failed, &[]).unwrap();
    let out = graphity()
        .current_dir(root.path())
        .args(["jobs", "--json"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("\"scheduled\"") && stdout.contains("\"failed\""),
        "{stdout}"
    );
}
