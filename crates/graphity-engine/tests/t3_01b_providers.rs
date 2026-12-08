//! T3.01.B / V19 — independent black-box verification of the provider
//! architecture. This suite is deliberately adversarial and carries its own
//! fixture provider: it must not depend on any implementation detail beyond
//! the public API (`provider_manifest`, `provider_protocol`,
//! `provider_adapter`, `semantic_adapter`).
//!
//! Acceptance (R19): external sample provider passes the versioned contract
//! and permission tests; invalid or ambiguous input fails closed.

#![cfg(unix)]

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use graphity_engine::provider_adapter::ExternalSemanticProvider;
use graphity_engine::provider_manifest::{load_manifest, ManifestError, ProviderRegistry};
use graphity_engine::provider_protocol::{run_conformance, ProtocolError, ProviderSession};
use graphity_engine::semantic_adapter::{
    Policy, SemanticAdapter, SemanticError, SemanticProvider, SemanticRequest,
};

/// Adversarial provider. Modes:
/// hello-side: ok / nocap / wrongid / badversion / reject / garbage / silent /
///             preline (garbage line before the ready line)
/// extract-side: echo / fail / flood / dupline / idswap / nooutput /
///               unknownop / earlyexit / badutf8
/// shutdown-side: exit0 (default) / exit3
const ADVERSARIAL_PROVIDER_SH: &str = r#"#!/bin/sh
HELLO_MODE=${1:-ok}
EXTRACT_MODE=${2:-echo}
while IFS= read -r line; do
  case "$line" in
    *'"op":"hello"'*)
      if [ "$HELLO_MODE" = "preline" ]; then printf '%s\n' 'garbage before the ready line'; fi
      case "$HELLO_MODE" in
        nocap) printf '%s\n' '{"capabilities":[],"op":"ready","protocol_version":1,"provider":"adv","version":"9.9.9"}';;
        wrongid) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":1,"provider":"not-adv","version":"9.9.9"}';;
        badversion) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":2,"provider":"adv","version":"9.9.9"}';;
        reject) printf '%s\n' '{"op":"reject","reason":"closed for verification"}';;
        garbage) printf '%s\n' '{{{{ not json }}}}';;
        silent) sleep 30;;
        *) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":1,"provider":"adv","version":"9.9.9"}';;
      esac;;
    *'"op":"extract"'*)
      id=${line##*'"id":"'}; id=${id%%'"'*}
      case "$EXTRACT_MODE" in
        fail) printf '%s\n' '{"id":"'"$id"'","message":"adversarial error op","op":"error"}';;
        flood) head -c 200000 /dev/zero | tr '\0' 'y'; printf '\n';;
        dupline) printf '%s%s\n' '{"id":"'"$id"'","op":"result","output":"a"}' '{"id":"'"$id"'","op":"result","output":"b"}';;
        idswap) printf '%s\n' '{"id":"other-id","op":"result","output":"echo","truncated":false}';;
        nooutput) printf '%s\n' '{"id":"'"$id"'","op":"result","truncated":false}';;
        unknownop) printf '%s\n' '{"id":"'"$id"'","op":"banana"}';;
        earlyexit) exit 7;;
        badutf8) printf '\377\376bad\n';;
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
      [ "$3" = "exit3" ] && exit 3
      exit 0;;
  esac
done
exit 0
"#;

struct Adversary {
    dir: tempfile::TempDir,
}

impl Adversary {
    fn new(hello: &str, extract: &str, shutdown: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("adv.sh");
        std::fs::write(&script, ADVERSARIAL_PROVIDER_SH).unwrap();
        std::fs::set_permissions(&script, Permissions::from_mode(0o755)).unwrap();
        let manifest = format!(
            r#"{{"manifest_version":1,"id":"adv","name":"Adversarial","version":"9.9.9",
                "protocol_version":1,"program":"{}","args":["{hello}","{extract}","{shutdown}"],
                "capabilities":["semantic-extraction"],
                "permissions":{{"external":false,"network":false,"filesystem":"none"}},
                "max_output_bytes":65536,"timeout_secs":10}}"#,
            script.display(),
        );
        std::fs::write(dir.path().join("provider.json"), manifest).unwrap();
        Self { dir }
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.path().join("provider.json")
    }

    fn manifest(&self) -> graphity_engine::provider_manifest::ProviderManifest {
        load_manifest(&self.manifest_path()).unwrap()
    }

    fn session(&self) -> Result<ProviderSession, ProtocolError> {
        // Tests run in parallel threads: another thread forking while this
        // fixture's script file was still open for writing makes exec fail
        // with ETXTBSY ("Text file busy"). That is a fixture race, not a
        // provider fault, so retry briefly before reporting a spawn failure.
        let manifest = self.manifest();
        let mut attempts = 0;
        loop {
            match ProviderSession::open(
                &manifest,
                &["semantic-extraction"],
                Duration::from_secs(5),
                &[],
            ) {
                Err(ProtocolError::Spawn(msg))
                    if msg.contains("Text file busy") && attempts < 40 =>
                {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(25));
                }
                other => return other,
            }
        }
    }
}

const T: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// registry fail-closed behaviour
// ---------------------------------------------------------------------------

#[test]
fn registry_refuses_a_directory_containing_any_invalid_manifest() {
    let good = Adversary::new("ok", "echo", "exit0");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("good.json"),
        std::fs::read(good.manifest_path()).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("broken.json"), "{ not json").unwrap();
    let err = ProviderRegistry::scan_dir(dir.path()).unwrap_err();
    assert!(matches!(err, ManifestError::Parse { .. }), "{err}");
}

#[test]
fn registry_scan_is_flat_json_only() {
    let good = Adversary::new("ok", "echo", "exit0");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("good.json"),
        std::fs::read(good.manifest_path()).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("notes.txt"), "ignore me").unwrap();
    std::fs::create_dir_all(dir.path().join("nested/ignored")).unwrap();
    std::fs::write(
        dir.path().join("nested/ignored/hidden.json"),
        std::fs::read(good.manifest_path()).unwrap(),
    )
    .unwrap();
    let reg = ProviderRegistry::scan_dir(dir.path()).unwrap();
    assert_eq!(
        reg.ids(),
        vec!["adv"],
        "only top-level *.json manifests load"
    );
}

// ---------------------------------------------------------------------------
// protocol fail-closed behaviour (fuzz-style replies)
// ---------------------------------------------------------------------------

#[test]
fn protocol_downgrade_attempt_is_rejected() {
    let adv = Adversary::new("badversion", "echo", "exit0");
    let err = adv.session().unwrap_err();
    assert!(
        matches!(
            err,
            ProtocolError::VersionMismatch {
                host: 1,
                provider: 2
            }
        ),
        "{err}"
    );
}

#[test]
fn two_json_documents_on_one_line_are_malformed() {
    let adv = Adversary::new("ok", "dupline", "exit0");
    let mut s = adv.session().unwrap();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(matches!(err, ProtocolError::Malformed(_)), "{err}");
    assert!(err.to_string().contains("extract reply"), "{err}");
}

#[test]
fn wrong_id_echo_is_rejected() {
    let adv = Adversary::new("ok", "idswap", "exit0");
    let mut s = adv.session().unwrap();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(
        matches!(err, ProtocolError::IdMismatch { ref expected, ref actual } if expected == "req-1" && actual == "other-id"),
        "{err}"
    );
}

#[test]
fn result_without_output_is_malformed_and_unknown_ops_fail_closed() {
    let adv = Adversary::new("ok", "nooutput", "exit0");
    let mut s = adv.session().unwrap();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(err.to_string().contains("output"), "{err}");

    let adv = Adversary::new("ok", "unknownop", "exit0");
    let mut s = adv.session().unwrap();
    let err = s.extract("req-2", "x", 1024).unwrap_err();
    assert!(err.to_string().contains("banana"), "{err}");
}

#[test]
fn garbage_line_before_the_handshake_is_malformed() {
    let adv = Adversary::new("preline", "echo", "exit0");
    let err = adv.session().unwrap_err();
    assert!(matches!(err, ProtocolError::Malformed(_)), "{err}");
}

#[test]
fn invalid_utf8_on_the_wire_is_reported_not_decoded() {
    let adv = Adversary::new("ok", "badutf8", "exit0");
    let mut s = adv.session().unwrap();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(err.to_string().contains("UTF-8"), "{err}");
}

#[test]
fn provider_exiting_mid_session_is_reported_promptly() {
    let adv = Adversary::new("ok", "earlyexit", "exit0");
    let mut s = adv.session().unwrap();
    let started = std::time::Instant::now();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(matches!(err, ProtocolError::Malformed(_)), "{err}");
    assert!(
        started.elapsed() < T,
        "mid-session exit must surface immediately, not hang"
    );
}

#[test]
fn host_output_cap_rejects_a_200kb_line() {
    let adv = Adversary::new("ok", "flood", "exit0");
    let mut s = adv.session().unwrap();
    let err = s.extract("req-1", "x", 1024).unwrap_err();
    assert!(matches!(err, ProtocolError::CapExceeded { .. }), "{err}");
}

// ---------------------------------------------------------------------------
// conformance detects each contract violation
// ---------------------------------------------------------------------------

#[test]
fn conformance_pinpoints_the_failed_contract_check_per_mode() {
    // (hello mode, extract mode, failing check)
    let cases: [(&str, &str, &str); 5] = [
        ("nocap", "echo", "handshake-negotiation"),
        ("wrongid", "echo", "handshake-negotiation"),
        ("ok", "idswap", "extract-contract"),
        ("ok", "unknownop", "extract-contract"),
        ("ok", "echo", "shutdown-exit-zero"), // shutdown mode exit3 below
    ];
    for (hello, extract, failing) in cases {
        let shutdown = if failing == "shutdown-exit-zero" {
            "exit3"
        } else {
            "exit0"
        };
        let adv = Adversary::new(hello, extract, shutdown);
        let report = run_conformance(&adv.manifest(), &[]);
        assert!(
            !report.all_passed(),
            "{hello}/{extract}/{shutdown} must not pass conformance: {report:?}"
        );
        assert!(
            !report.check(failing).passed,
            "{hello}/{extract}/{shutdown}: check `{failing}` must fail: {report:?}"
        );
    }
}

#[test]
fn conformance_always_records_the_full_check_list() {
    let adv = Adversary::new("silent", "echo", "exit0");
    let report = run_conformance(&adv.manifest(), &[]);
    assert_eq!(
        report.checks.len(),
        5,
        "even a dead session records all checks"
    );
    assert!(!report.all_passed());
}

#[test]
fn conformance_passes_an_honest_provider_end_to_end() {
    let adv = Adversary::new("ok", "echo", "exit0");
    let report = run_conformance(&adv.manifest(), &[]);
    assert!(
        report.all_passed(),
        "honest echo provider must conform: {report:?}"
    );
}

// ---------------------------------------------------------------------------
// permission contract: the registry-sourced provider keeps its enforcement
// ---------------------------------------------------------------------------

#[test]
fn registry_sourced_provider_is_bound_to_its_declared_permissions() {
    let external = Adversary::new("ok", "echo", "exit0");
    let mut raw = std::fs::read_to_string(external.manifest_path()).unwrap();
    raw = raw.replace("\"external\":false", "\"external\":true");
    std::fs::write(external.manifest_path(), raw).unwrap();
    let reg = ProviderRegistry::from_files([&external.manifest_path()]).unwrap();
    let loaded = reg.get("adv").unwrap();
    assert!(loaded.manifest.permissions.external);
    let provider = ExternalSemanticProvider::new(loaded.manifest.clone());
    assert!(provider.is_external());

    let mut policy = Policy::new("ws-verify");
    policy.timeout = T;
    let mut adapter = SemanticAdapter::new(provider, policy.clone());
    let ctx = String::new();
    let err = adapter
        .analyze(&SemanticRequest {
            source_id: "s",
            relative_path: "p",
            anchor: "a",
            text: "retry limit 3",
            context_fingerprint: &ctx,
        })
        .unwrap_err();
    assert!(
        matches!(err, SemanticError::ExternalDenied),
        "an external registry provider must be denied by default policy: {err}"
    );

    // Opt-in policy lets it through (echo of the prompt is not valid concept
    // JSON, so the adapter must report malformed output, not silently accept).
    policy.allow_external = true;
    let provider = ExternalSemanticProvider::new(reg.get("adv").unwrap().manifest.clone());
    let mut adapter = SemanticAdapter::new(provider, policy);
    let err = adapter
        .analyze(&SemanticRequest {
            source_id: "s",
            relative_path: "p",
            anchor: "a",
            text: "retry limit 3",
            context_fingerprint: &ctx,
        })
        .unwrap_err();
    assert!(
        matches!(
            err,
            SemanticError::Malformed(_) | SemanticError::Provider(_)
        ),
        "opt-in external provider runs, but its non-JSON reply is rejected: {err}"
    );
}
