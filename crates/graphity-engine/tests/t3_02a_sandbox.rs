//! T3.02.A / V20 — provider sandbox enforcement: a provider's declared
//! `network` and `filesystem` permissions must be enforced by the OS, not
//! merely recorded. Every check is adversarial-positive/negative: a blocked
//! worker must fail (never silently succeed), and the identical worker with
//! the permission granted — or run unsandboxed as an ambient baseline — must
//! succeed, proving the failure comes from the sandbox rather than the
//! environment.
//!
//! Adverse criterion (V20): invalid or ambiguous declarations fail closed —
//! `workspace-write` without write roots is refused outright.

#![cfg(unix)]

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command as HostCommand;
use std::time::Duration;

use graphity_engine::command_provider::CommandProvider;
use graphity_engine::provider_manifest::load_manifest;
use graphity_engine::provider_protocol::{run_conformance, ProviderSession};
use graphity_engine::semantic_adapter::SemanticProvider;

const T: Duration = Duration::from_secs(10);

/// Ambient baseline: run `script` directly, unsandboxed, and require success.
/// This records that the environment allows the payload, so a failure of the
/// identical sandboxed worker is attributable to the sandbox alone.
fn assert_ambient_baseline(script: &str) {
    let status = HostCommand::new("/bin/bash")
        .arg("-c")
        .arg(script)
        .status()
        .expect("ambient baseline worker must start");
    assert!(
        status.success(),
        "ambient baseline must succeed before sandboxing is asserted (exit: {status})"
    );
}

fn worker(id: &str, script: &str, network: bool, write_roots: Vec<PathBuf>) -> CommandProvider {
    CommandProvider {
        id: id.into(),
        model: "m".into(),
        program: "/bin/bash".into(),
        args: vec!["-c".into(), script.into()],
        external: false,
        max_output_bytes: 4096,
        network,
        write_roots,
    }
}

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

// ---------------------------------------------------------------------------
// network enforcement
// ---------------------------------------------------------------------------

/// A provider with `network: false` cannot open a TCP connection to a listener
/// the test host holds open; the identical provider with `network: true` can.
#[test]
fn network_false_blocks_tcp_connect_and_true_allows_it() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener for the probe");
    let port = listener.local_addr().unwrap().port();
    let script = format!("exec 3<>/dev/tcp/127.0.0.1/{port} || exit 71; exit 0");

    // Ambient (unsandboxed) execution of the same payload succeeds — the
    // environment allows it, so any failure below comes from the sandbox.
    assert_ambient_baseline(&script);

    let denied = worker("net-deny", &script, false, Vec::new());
    let err = denied
        .complete("", T)
        .expect_err("a network:false worker must not be able to open a TCP connection");
    assert!(
        err.to_string().contains("worker failed"),
        "the blocked connect must surface as a worker failure: {err}"
    );

    // The identical worker with the permission granted must connect (the
    // listener stays open for the whole test).
    let allowed = worker("net-allow", &script, true, Vec::new());
    allowed
        .complete("", T)
        .expect("the identical worker with network granted must connect");
    drop(listener);
}

// ---------------------------------------------------------------------------
// filesystem write enforcement
// ---------------------------------------------------------------------------

/// `write_roots` empty: the worker cannot create a file anywhere.
#[test]
fn no_write_roots_denies_file_creation() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("must-not-exist.txt");
    let script = format!(": > '{}' || exit 71; exit 0", target.display());
    assert_ambient_baseline(&script);
    // The ambient baseline legitimately created the file; clear it so the
    // sandbox assertion below starts from a clean state.
    std::fs::remove_file(&target).unwrap();

    let denied = worker("fs-deny", &script, false, Vec::new());
    let err = denied.complete("", T).expect_err("write must be denied");
    assert!(err.to_string().contains("worker failed"), "{err}");
    assert!(
        !target.exists(),
        "the sandboxed worker must not have created the file"
    );
}

/// `write_roots` non-empty: writes inside a granted root succeed, writes
/// outside every root are denied.
#[test]
fn write_roots_allow_inside_and_deny_outside() {
    let granted = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();

    let inside = granted.path().join("inside.txt");
    let ok_script = format!(": > '{}' || exit 71; exit 0", inside.display());
    assert_ambient_baseline(&ok_script);

    let allowed = worker(
        "fs-allow-inside",
        &ok_script,
        false,
        vec![granted.path().to_path_buf()],
    );
    allowed
        .complete("", T)
        .expect("writes beneath a granted root must succeed");
    assert!(inside.exists(), "the permitted write must have landed");

    let blocked_path = outside.path().join("outside.txt");
    let deny_script = format!(": > '{}' || exit 71; exit 0", blocked_path.display());
    let denied = worker(
        "fs-deny-outside",
        &deny_script,
        false,
        vec![granted.path().to_path_buf()],
    );
    let err = denied
        .complete("", T)
        .expect_err("writes outside every root must be denied");
    assert!(err.to_string().contains("worker failed"), "{err}");
    assert!(
        !blocked_path.exists(),
        "no file may appear outside the granted root"
    );
}

/// A manifest-driven provider (the T3.01 seam) runs under the same sandbox:
/// the handshake works with `filesystem: none`, and an ambiguous
/// `workspace-write` declaration (no roots) fails closed at open.
#[test]
fn manifest_providers_are_sandboxed_and_ambiguous_write_scope_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        "minimal_provider.sh",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"op":"hello"'*) printf '%s\n' '{"capabilities":["semantic-extraction"],"op":"ready","protocol_version":1,"provider":"sand","version":"1.0.0"}';;
    *'"op":"extract"'*)
      id=${line##*'"id":"'}; id=${id%%'"'*}
      prompt=${line##*'"prompt":"'}; prompt=${prompt%%'"'*}
      if [ -z "$prompt" ]; then
        printf '%s\n' '{"id":"'"$id"'","message":"empty prompt rejected","op":"error"}'
      else
        printf '%s\n' '{"id":"'"$id"'","op":"result","output":"ok","truncated":false}'
      fi;;
    *'"op":"shutdown"'*) exit 0;;
  esac
done
exit 0
"#,
    );
    let manifest_body = |fs_scope: &str| {
        format!(
            r#"{{"manifest_version":1,"id":"sand","name":"Sand","version":"1.0.0",
                "protocol_version":1,"program":"{}","args":[],
                "capabilities":["semantic-extraction"],
                "permissions":{{"external":false,"network":false,"filesystem":"{fs_scope}"}},
                "max_output_bytes":4096,"timeout_secs":10}}"#,
            script.display()
        )
    };

    // filesystem: none — the session opens and the sandbox is active.
    let manifest_none = dir.path().join("none.json");
    std::fs::write(&manifest_none, manifest_body("none")).unwrap();
    let manifest = load_manifest(&manifest_none).unwrap();
    let mut session = ProviderSession::open(&manifest, &["semantic-extraction"], T, &[])
        .expect("a filesystem:none provider must start under the sandbox");
    let out = session
        .extract("req-1", "x", 1024)
        .expect("extract round-trip");
    assert_eq!(out, "ok");
    session.shutdown().expect("clean shutdown");

    // filesystem: workspace-write with no roots — ambiguous, refused.
    let manifest_write = dir.path().join("write.json");
    std::fs::write(&manifest_write, manifest_body("workspace-write")).unwrap();
    let manifest = load_manifest(&manifest_write).unwrap();
    let err = ProviderSession::open(&manifest, &["semantic-extraction"], T, &[])
        .expect_err("workspace-write without roots must fail closed");
    assert!(
        err.to_string().contains("workspace-write") || err.to_string().contains("ambiguous"),
        "{err}"
    );

    // Conformance still passes end to end under sandbox enforcement.
    let report = run_conformance(&load_manifest(&manifest_none).unwrap(), &[]);
    assert!(
        report.all_passed(),
        "conformance must hold under sandbox enforcement: {report:?}"
    );
}

/// The stderr redaction seam keeps working under the sandbox: failures from a
/// sandboxed worker still carry only redacted stderr.
#[test]
fn sandboxed_worker_failures_keep_stderr_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(
        dir.path(),
        "leaky.sh",
        "echo 'connect failed: Authorization: Bearer abcdef0123456789' >&2\nexit 3\n",
    );
    let provider = CommandProvider {
        id: "leaky-sandbox".into(),
        model: "m".into(),
        program: script,
        args: vec![],
        external: false,
        max_output_bytes: 4096,
        network: false,
        write_roots: Vec::new(),
    };
    let err = provider.complete("", T).expect_err("must fail");
    let rendered = err.to_string();
    assert!(rendered.contains("[REDACTED]"), "{rendered}");
    assert!(!rendered.contains("abcdef0123456789"), "{rendered}");
}
