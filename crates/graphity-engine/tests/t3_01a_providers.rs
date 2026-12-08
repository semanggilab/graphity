//! T3.01.A / V19 — extensible provider architecture.
//!
//! Acceptance (R19): "External sample provider passes versioned contract and
//! permission tests". The sample provider is a POSIX-sh script speaking the
//! versioned stdio JSON protocol (protocol_version 1); it exercises the happy
//! path and every fail-closed branch of the manifest, negotiation, protocol and
//! lifecycle layers.

#![cfg(unix)]

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use graphity_engine::provider_adapter::ExternalSemanticProvider;
use graphity_engine::provider_manifest::{
    load_manifest, ManifestError, ProviderRegistry, MANIFEST_VERSION, PROTOCOL_VERSION,
};
use graphity_engine::provider_protocol::{run_conformance, ProtocolError, ProviderSession};
use graphity_engine::semantic_adapter::{
    Policy, SemanticAdapter, SemanticError, SemanticProvider, SemanticRequest,
};

// ---------------------------------------------------------------------------
// fixture: a parameterised sample provider written to a temp dir per test
// ---------------------------------------------------------------------------

/// One script, many behaviours; the mode arrives via `args` in the manifest.
/// Modes: echo (conformant), concepts (conformant canned analysis), nocap
/// (grants no capabilities), wrongid (claims another provider id), reject
/// (rejects the handshake), garbage (unparseable hello reply), fail (error op),
/// flood (ignores the output cap), slow (never answers), exit3 (shutdown exit 3).
const SAMPLE_PROVIDER_SH: &str = r#"#!/bin/sh
MODE=${1:-echo}
while IFS= read -r line; do
  case "$line" in
    *'"op":"hello"'*)
      case "$MODE" in
        nocap) printf '%s\n' '{"capabilities":[],"op":"ready","protocol_version":1,"provider":"sample","version":"1.0.0"}';;
        wrongid) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":1,"provider":"someone-else","version":"1.0.0"}';;
        reject) printf '%s\n' '{"op":"reject","reason":"not accepting work"}';;
        garbage) printf '%s\n' 'this is not json at all';;
        silent) sleep 30;;
        blockedstdin) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":1,"provider":"sample","version":"1.0.0"}'; sleep 4; exit 0;;
        *) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":1,"provider":"sample","version":"1.0.0"}';;
      esac;;
    *'"op":"extract"'*)
      id=${line##*'"id":"'}; id=${id%%'"'*}
      case "$MODE" in
        concepts) printf '%s\n' '{"id":"'"$id"'","op":"result","output":"{\"concepts\":[{\"kind\":\"policy\",\"name\":\"Retry\",\"quote\":\"retry limit\",\"relations\":[]}]}","truncated":false}';;
        fail) printf '%s\n' '{"id":"'"$id"'","message":"forced failure","op":"error"}';;
        flood) head -c 100000 /dev/zero | tr '\0' 'x'; printf '\n';;
        slow) sleep 30;;
        *)
          prompt=${line##*'"prompt":"'}; prompt=${prompt%%'"'*}
          mo=${line##*'"max_output_bytes":'}; mo=${mo%%,*}
          if [ -z "$prompt" ]; then
            printf '%s\n' '{"id":"'"$id"'","message":"empty prompt rejected","op":"error"}'
          else
            out=$(printf '%s' "$prompt" | cut -c1-"$mo")
            printf '%s\n' '{"id":"'"$id"'","op":"result","output":"'"$out"'","truncated":false}'
          fi;;
      esac;;
    *'"op":"shutdown"'*)
      case "$MODE" in
        exit3) exit 3;;
        *) exit 0;;
      esac;;
  esac
done
exit 0
"#;

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        Self::with_manifest(mode, false, "sample")
    }

    fn with_manifest(mode: &str, external: bool, id: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("sample_provider.sh");
        std::fs::write(&script, SAMPLE_PROVIDER_SH).unwrap();
        std::fs::set_permissions(&script, Permissions::from_mode(0o755)).unwrap();
        let manifest = dir.path().join("provider.json");
        std::fs::write(
            &manifest,
            format!(
                r#"{{
  "manifest_version": {MANIFEST_VERSION},
  "id": "{id}",
  "name": "Sample Provider",
  "version": "1.0.0",
  "protocol_version": {PROTOCOL_VERSION},
  "program": "{}",
  "args": ["{mode}"],
  "capabilities": ["semantic-extraction"],
  "permissions": {{"external": {external}, "network": false, "filesystem": "none"}},
  "max_output_bytes": 65536,
  "timeout_secs": 10
}}"#,
                script.display(),
            ),
        )
        .unwrap();
        Self { dir }
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.path().join("provider.json")
    }

    fn manifest(&self) -> graphity_engine::provider_manifest::ProviderManifest {
        load_manifest(&self.manifest_path()).unwrap()
    }
}

fn raw_manifest(path: &Path, body: &str) -> PathBuf {
    std::fs::write(path, body).unwrap();
    path.to_path_buf()
}

// ---------------------------------------------------------------------------
// conformance: the versioned contract
// ---------------------------------------------------------------------------

#[test]
fn sample_provider_passes_the_full_conformance_suite() {
    let fx = Fixture::new("echo");
    let report = run_conformance(&fx.manifest(), &[]);
    assert!(
        report.all_passed(),
        "conformant sample must pass every check: {report:?}"
    );
    let names: Vec<&str> = report.checks.iter().map(|c| c.name).collect();
    assert!(names.contains(&"handshake-negotiation"));
    assert!(names.contains(&"extract-contract"));
    assert!(names.contains(&"error-op-reporting"));
    assert!(names.contains(&"output-cap-honoured"));
    assert!(names.contains(&"shutdown-exit-zero"));
}

#[test]
fn conformance_fails_a_provider_that_violates_the_output_cap() {
    let fx = Fixture::new("flood");
    let report = run_conformance(&fx.manifest(), &[]);
    assert!(!report.all_passed(), "flood provider must fail: {report:?}");
}

#[test]
fn conformance_fails_a_provider_that_exits_nonzero_on_shutdown() {
    let fx = Fixture::new("exit3");
    let report = run_conformance(&fx.manifest(), &[]);
    assert!(
        !report.check("shutdown-exit-zero").passed,
        "exit 3 on shutdown must fail the lifecycle check: {report:?}"
    );
    assert!(!report.all_passed());
}

#[test]
fn conformance_fails_a_provider_that_never_answers() {
    let fx = Fixture::new("slow");
    let report = run_conformance(&fx.manifest(), &[]);
    assert!(
        !report.all_passed(),
        "unresponsive provider must fail: {report:?}"
    );
}

// ---------------------------------------------------------------------------
// manifest validation (fail closed)
// ---------------------------------------------------------------------------

#[test]
fn registry_scans_a_directory_and_lists_providers_by_id() {
    let a = Fixture::with_manifest("echo", false, "alpha");
    let b = Fixture::with_manifest("concepts", false, "beta");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("alpha.json"),
        std::fs::read(a.manifest_path()).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("beta.json"),
        std::fs::read(b.manifest_path()).unwrap(),
    )
    .unwrap();
    let reg = ProviderRegistry::scan_dir(dir.path()).unwrap();
    assert_eq!(reg.ids(), vec!["alpha", "beta"]);
    assert!(reg.get("alpha").is_some());
    assert!(reg.get("missing").is_none());
}

#[test]
fn registry_rejects_duplicate_provider_ids() {
    let a = Fixture::with_manifest("echo", false, "same");
    let b = Fixture::with_manifest("echo", false, "same");
    let err = ProviderRegistry::from_files([&a.manifest_path(), &b.manifest_path()]).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "{err}");
}

#[test]
fn manifest_rejects_unknown_fields() {
    let dir = tempfile::tempdir().unwrap();
    let p = raw_manifest(
        &dir.path().join("provider.json"),
        r#"{"manifest_version":1,"id":"x","name":"X","version":"1.0.0","protocol_version":1,
            "program":"/bin/sh","capabilities":["semantic-extraction"],
            "permissions":{"external":false,"network":false,"filesystem":"none"},
            "max_output_bytes":1024,"timeout_secs":5,"sneaky_field":42}"#,
    );
    let err = load_manifest(&p).unwrap_err();
    assert!(err.to_string().contains("unknown field"), "{err}");
}

#[test]
fn manifest_rejects_wrong_manifest_and_protocol_versions() {
    let dir = tempfile::tempdir().unwrap();
    let base = |ver_key: &str, ver: u32| {
        let mv = if ver_key == "manifest_version" {
            ver
        } else {
            1
        };
        let pv = if ver_key == "protocol_version" {
            ver
        } else {
            1
        };
        format!(
            r#"{{"manifest_version":{mv},"id":"x","name":"X","version":"1.0.0","protocol_version":{pv},
                "program":"/bin/sh","capabilities":["semantic-extraction"],
                "permissions":{{"external":false,"network":false,"filesystem":"none"}},"max_output_bytes":65536,"timeout_secs":10}}"#
        )
    };
    let e1 = load_manifest(&raw_manifest(
        &dir.path().join("m1.json"),
        &base("manifest_version", 2),
    ))
    .unwrap_err();
    assert!(
        matches!(e1, ManifestError::Invalid { field, .. } if field == "manifest_version"),
        "{e1}"
    );
    let e2 = load_manifest(&raw_manifest(
        &dir.path().join("m2.json"),
        &base("protocol_version", 99),
    ))
    .unwrap_err();
    assert!(
        matches!(e2, ManifestError::Invalid { field, .. } if field == "protocol_version"),
        "{e2}"
    );
    assert_eq!(MANIFEST_VERSION, 1);
    assert_eq!(PROTOCOL_VERSION, 1);
}

#[test]
fn manifest_rejects_relative_program_unknown_capability_and_bad_fs_scope() {
    let dir = tempfile::tempdir().unwrap();
    let e1 = load_manifest(&raw_manifest(
        &dir.path().join("m1.json"),
        r#"{"manifest_version":1,"id":"x","name":"X","version":"1.0.0","protocol_version":1,
            "program":"sh","capabilities":["semantic-extraction"],
            "permissions":{"external":false,"network":false,"filesystem":"none"},"max_output_bytes":65536,"timeout_secs":10}"#,
    ));
    match e1 {
        Err(ManifestError::Invalid { field, .. }) => assert_eq!(field, "program"),
        other => panic!("expected Invalid(program), got {other:?}"),
    }
    let e2 = load_manifest(&raw_manifest(
        &dir.path().join("m2.json"),
        r#"{"manifest_version":1,"id":"x","name":"X","version":"1.0.0","protocol_version":1,
            "program":"/bin/sh","capabilities":["teleport"],
            "permissions":{"external":false,"network":false,"filesystem":"none"},"max_output_bytes":65536,"timeout_secs":10}"#,
    ));
    match e2 {
        Err(ManifestError::Invalid { field, .. }) => assert_eq!(field, "capabilities"),
        other => panic!("expected Invalid(capabilities), got {other:?}"),
    }
    let e3 = load_manifest(&raw_manifest(
        &dir.path().join("m3.json"),
        r#"{"manifest_version":1,"id":"x","name":"X","version":"1.0.0","protocol_version":1,
            "program":"/bin/sh","capabilities":["semantic-extraction"],
            "permissions":{"external":false,"network":false,"filesystem":"everything"},"max_output_bytes":65536,"timeout_secs":10}"#,
    ));
    match e3 {
        Err(ManifestError::Invalid { field, .. }) => assert_eq!(field, "permissions.filesystem"),
        other => panic!("expected Invalid(permissions.filesystem), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// protocol + lifecycle (fail closed)
// ---------------------------------------------------------------------------

#[test]
fn negotiation_fails_closed_when_the_provider_grants_fewer_capabilities() {
    let fx = Fixture::new("nocap");
    let err = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(5),
        &[],
    )
    .unwrap_err();
    assert!(err.to_string().contains("capability"), "{err}");
}

#[test]
fn handshake_fails_closed_on_identity_mismatch_and_garbage() {
    let fx = Fixture::new("wrongid");
    let err = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(5),
        &[],
    )
    .unwrap_err();
    assert!(
        matches!(err, ProtocolError::IdentityMismatch { .. }),
        "{err}"
    );

    let fx = Fixture::new("garbage");
    let err = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(5),
        &[],
    )
    .unwrap_err();
    assert!(matches!(err, ProtocolError::Malformed(_)), "{err}");
}

#[test]
fn reject_op_is_reported_as_a_negotiation_failure() {
    let fx = Fixture::new("reject");
    let err = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(5),
        &[],
    )
    .unwrap_err();
    assert!(matches!(err, ProtocolError::Rejected(_)), "{err}");
    assert!(err.to_string().contains("not accepting work"), "{err}");
}

#[test]
fn error_op_is_surfaced_as_a_provider_failure() {
    let fx = Fixture::new("fail");
    let mut s = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(5),
        &[],
    )
    .unwrap();
    let err = s.extract("req-1", "anything", 1024).unwrap_err();
    assert!(err.to_string().contains("forced failure"), "{err}");
}

#[test]
fn oversize_output_is_rejected_by_the_host_cap() {
    let fx = Fixture::new("flood");
    let mut s = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(5),
        &[],
    )
    .unwrap();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(err.to_string().contains("cap"), "{err}");
}

#[test]
fn unresponsive_provider_times_out_within_the_deadline() {
    let fx = Fixture::new("silent");
    let started = Instant::now();
    let err = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(1),
        &[],
    )
    .unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "timeout must be bounded, took {:?}",
        started.elapsed()
    );
}

#[test]
fn provider_that_stops_reading_stdin_cannot_block_the_deadline() {
    let fx = Fixture::new("blockedstdin");
    let started = Instant::now();
    let mut session = ProviderSession::open(
        &fx.manifest(),
        &["semantic-extraction"],
        Duration::from_secs(1),
        &[],
    )
    .unwrap();
    let err = session
        .extract("request", &"x".repeat(1024 * 1024), 1024)
        .unwrap_err();
    assert!(matches!(err, ProtocolError::TimedOut), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "took {:?}",
        started.elapsed()
    );
}

// ---------------------------------------------------------------------------
// permission contract via the semantic adapter
// ---------------------------------------------------------------------------

#[test]
fn external_provider_is_denied_by_default_workspace_policy() {
    let fx = Fixture::with_manifest("concepts", true, "sample");
    let provider = ExternalSemanticProvider::new(fx.manifest());
    assert!(provider.is_external());
    let policy = Policy::new("ws");
    assert!(!policy.allow_external);
    let mut adapter = SemanticAdapter::new(provider, policy);
    let ctx = String::new();
    let text = "the retry limit is 3";
    let err = adapter
        .analyze(&SemanticRequest {
            source_id: "s",
            relative_path: "p.md",
            anchor: "a",
            text,
            context_fingerprint: &ctx,
        })
        .unwrap_err();
    assert!(matches!(err, SemanticError::ExternalDenied), "{err}");
}

#[test]
fn local_provider_with_opt_in_returns_validated_concepts_and_caches() {
    let fx = Fixture::with_manifest("concepts", false, "sample");
    let provider = ExternalSemanticProvider::new(fx.manifest());
    assert!(!provider.is_external());
    let mut policy = Policy::new("ws");
    policy.timeout = Duration::from_secs(10);
    let mut adapter = SemanticAdapter::new(provider, policy);
    let ctx = String::new();
    let text = "the retry limit is 3";
    let a1 = adapter
        .analyze(&SemanticRequest {
            source_id: "s",
            relative_path: "p.md",
            anchor: "a",
            text,
            context_fingerprint: &ctx,
        })
        .unwrap();
    assert!(!a1.cache_hit);
    assert_eq!(a1.concepts.len(), 1);
    assert_eq!(a1.concepts[0].name, "Retry");
    assert_eq!(a1.concepts[0].quote, "retry limit");
    let a2 = adapter
        .analyze(&SemanticRequest {
            source_id: "s",
            relative_path: "p.md",
            anchor: "a",
            text,
            context_fingerprint: &ctx,
        })
        .unwrap();
    assert!(a2.cache_hit, "second analysis must be served from cache");
    assert_eq!(adapter.calls(), 1, "cache hit must not call the provider");
}
