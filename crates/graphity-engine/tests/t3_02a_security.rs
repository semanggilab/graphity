//! T3.02.A / V20 — production security hardening, engine level: secret
//! redaction on untrusted provider output, config-path confinement and
//! symlink isolation during indexing.

#![cfg(unix)]

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use graphity_engine::index::{index_repository, IndexOptions};
use graphity_engine::semantic_adapter::SemanticProvider;

const ADVERSARIAL_STDERR_SH: &str = r#"#!/bin/sh
echo 'call failed: Authorization: Bearer abcdef0123456789abcdef' >&2
echo 'prompt was: password = hunter2scape' >&2
exit 3
"#;

#[test]
fn provider_stderr_is_redacted_before_it_becomes_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("leaky.sh");
    std::fs::write(&script, ADVERSARIAL_STDERR_SH).unwrap();
    std::fs::set_permissions(&script, Permissions::from_mode(0o755)).unwrap();
    let manifest_path = dir.path().join("provider.json");
    std::fs::write(
        &manifest_path,
        format!(
            r#"{{"manifest_version":1,"id":"leaky","name":"Leaky","version":"1.0.0",
                "protocol_version":1,"program":"{}","args":[],
                "capabilities":["semantic-extraction"],
                "permissions":{{"external":false,"network":false,"filesystem":"none"}},
                "max_output_bytes":65536,"timeout_secs":10}}"#,
            script.display(),
        ),
    )
    .unwrap();
    // CommandProvider embeds the (capped) stderr in its failure message —
    // exactly the untrusted-output channel redaction must cover.
    let provider = graphity_engine::command_provider::CommandProvider {
        id: "leaky".into(),
        model: "m".into(),
        program: script,
        args: vec![],
        external: false,
        max_output_bytes: 4096,
        network: false,
        write_roots: Vec::new(),
    };
    let err = provider
        .complete("hello", Duration::from_secs(5))
        .expect_err("the adversarial provider must fail");
    let rendered = err.to_string();
    assert!(
        rendered.contains("[REDACTED]"),
        "untrusted stderr must be redacted: {rendered}"
    );
    assert!(!rendered.contains("abcdef0123456789"), "{rendered}");
    assert!(!rendered.contains("hunter2scape"), "{rendered}");
}

#[test]
fn config_storage_path_may_not_escape_the_repo_root() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join(".groundgraph.yaml"),
        "storage:\n  path: ../outside.db\n",
    )
    .unwrap();
    let err = index_repository(IndexOptions::docs_only(root.path()))
        .expect_err("a storage path outside the repo root must be rejected");
    assert!(err.to_string().contains("storage.path"), "{err}");
    assert!(!root.path().parent().unwrap().join("outside.db").exists());
}

#[test]
fn indexing_never_follows_a_docs_symlink_out_of_the_repo() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(
        outside.path().join("secret.md"),
        "THEUNIQUETOKEN classified material\n",
    )
    .unwrap();

    graphity_engine::init::init_repository(graphity_engine::init::InitOptions::new(root.path()))
        .expect("init");

    // The config written by init indexes docs; a symlink inside the docs
    // tree pointing outside must be reported/skipped, never followed.
    let docs = root.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("real.md"), "# real\nlegitimate note\n").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.md"), docs.join("linked.md")).unwrap();

    let result = index_repository(IndexOptions::docs_only(root.path())).unwrap();
    let _ = &result;
    let config = graphity_engine::config::load_config(root.path()).unwrap();
    let db = graphity_engine::config::resolve_storage_path(root.path(), &config).unwrap();
    let store = graphity_store::Store::open(db).unwrap();
    let nodes = store.list_all_nodes().unwrap();
    assert!(
        nodes.iter().all(|n| n.path.as_deref() != Some("linked.md")),
        "a symlinked doc must not be indexed as a node: {:?}",
        nodes.iter().map(|n| n.path.as_deref()).collect::<Vec<_>>()
    );
    // The outside content never reaches the content layer either.
    let conn = store.connection();
    let leaked: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH 'THEUNIQUETOKEN'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    assert_eq!(
        leaked, 0,
        "symlinked file content must not enter the FTS index"
    );
}
