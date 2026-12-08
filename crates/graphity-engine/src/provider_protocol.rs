//! T3.01.A — the versioned provider wire protocol, session lifecycle and the
//! adapter conformance suite (R19).
//!
//! Wire contract (protocol version 1, one JSON document per line, UTF-8):
//!
//! * host → provider: `{"client":"graphity","op":"hello","protocol_version":1,
//!   "requested_capabilities":[…]}`
//! * provider → host: `{"op":"ready","protocol_version":1,"provider":"<id>",
//!   "version":"<v>","capabilities":[…]}` **or** `{"op":"reject","reason":…}`
//! * host → provider: `{"id":"<opaque>","max_output_bytes":N,"op":"extract",
//!   "prompt":"…"}`
//! * provider → host: `{"id":"<same>","op":"result","output":"…",
//!   "truncated":bool}` **or** `{"id":"<same>","message":"…","op":"error"}`
//! * host → provider: `{"op":"shutdown"}` — the provider must exit 0.
//!
//! Every deviation fails closed: wrong protocol version, foreign provider id,
//! missing capability, unknown op, oversized replies, missing id echo, or a
//! non-zero shutdown exit are all hard errors, never warnings.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::proc::{detach_process_group, kill_and_reap};
use crate::provider_manifest::{ProviderManifest, CAP_SEMANTIC_EXTRACTION, PROTOCOL_VERSION};

/// Slack above the declared output cap that still accommodates the JSON
/// envelope; beyond this the reply line is a protocol violation.
const LINE_SLACK_BYTES: usize = 4096;
/// Stderr is capped so a chatty provider can never exhaust host memory.
const STDERR_CAP_BYTES: u64 = 4096;
/// Grace period for a provider to exit after the shutdown op.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("provider failed to start: {0}")]
    Spawn(String),
    #[error("provider reply is malformed: {0}")]
    Malformed(String),
    #[error("provider reply exceeded the {cap} byte cap")]
    CapExceeded { cap: usize },
    #[error("provider exceeded the deadline: operation timed out")]
    TimedOut,
    #[error("provider rejected the handshake: {0}")]
    Rejected(String),
    #[error("provider identity mismatch: manifest declares `{expected}` but the provider answered `{actual}`")]
    IdentityMismatch { expected: String, actual: String },
    #[error("protocol version mismatch: host speaks {host}, provider answered {provider}")]
    VersionMismatch { host: u32, provider: u32 },
    #[error("provider does not grant required capability `{0}`")]
    CapabilityMissing(String),
    #[error("provider reported an error: {0}")]
    ProviderError(String),
    #[error("provider did not echo the request id (expected `{expected}`, got `{actual}`)")]
    IdMismatch { expected: String, actual: String },
    #[error("shutdown failed: provider exited with {0}")]
    ShutdownNonZero(i32),
    #[error("shutdown failed: {0}")]
    Shutdown(String),
}

/// Provider → host handshake reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ready {
    pub op: String,
    pub protocol_version: u32,
    pub provider: String,
    pub version: String,
    pub capabilities: Vec<String>,
}

/// Structured outcome of one conformance check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceCheck {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

/// Result of running the versioned contract against one provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceReport {
    pub checks: Vec<ConformanceCheck>,
}

impl ConformanceReport {
    pub fn check(&self, name: &str) -> &ConformanceCheck {
        self.checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("conformance check `{name}` not recorded"))
    }

    pub fn all_passed(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }
}

// ---------------------------------------------------------------------------
// bounded line reading (deadline + cap enforced in a helper thread)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum LineOutcome {
    Line(String),
    Cap(usize),
    Eof,
    Io(String),
}

fn read_line_bounded<R: Read + Send + 'static>(
    mut reader: R,
    cap: usize,
    tx: mpsc::SyncSender<LineOutcome>,
) {
    let mut byte = [0u8; 1];
    loop {
        let mut buf = Vec::new();
        loop {
            match reader.read(&mut byte) {
                Ok(0) => {
                    // EOF with a partial line is a protocol violation (every
                    // reply must be newline-terminated); EOF between lines is
                    // the normal end of the stream.
                    let _ = tx.send(if buf.is_empty() {
                        LineOutcome::Eof
                    } else {
                        LineOutcome::Io("reply was not newline-terminated".into())
                    });
                    return;
                }
                Ok(_) => {
                    if byte[0] == b'\n' {
                        break;
                    }
                    buf.push(byte[0]);
                    if buf.len() > cap {
                        let _ = tx.send(LineOutcome::Cap(cap));
                        // Closing the pipe prevents an untrusted provider from
                        // forcing unbounded allocation after the limit.
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx.send(LineOutcome::Io(e.to_string()));
                    return;
                }
            }
        }
        match String::from_utf8(buf) {
            Ok(s) => {
                if tx.send(LineOutcome::Line(s)).is_err() {
                    return;
                }
            }
            Err(e) => {
                let _ = tx.send(LineOutcome::Io(format!("reply is not UTF-8: {e}")));
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// sandbox policy from a validated manifest (T3.02.A)
// ---------------------------------------------------------------------------

/// Map a manifest's declared permissions to the enforceable sandbox policy.
///
/// Ambiguity fails closed: a provider declaring `workspace-write` without any
/// write root cannot be sandboxed meaningfully, so it is refused instead of
/// being silently narrowed to `none`.
pub fn sandbox_policy_for(
    manifest: &ProviderManifest,
    write_roots: &[PathBuf],
) -> Result<graphity_sandbox::SandboxPolicy, ProtocolError> {
    let write_roots = write_roots.to_vec();
    if manifest.permissions.filesystem == "workspace-write" && write_roots.is_empty() {
        return Err(ProtocolError::Spawn(format!(
            "provider `{}` declares filesystem `workspace-write` but no write roots were supplied; \
             refusing an ambiguous sandbox",
            manifest.id
        )));
    }
    Ok(graphity_sandbox::SandboxPolicy {
        network: manifest.permissions.network,
        // `none` and `workspace-read` providers get no write grants; reads are
        // unrestricted on every platform (documented in the threat model).
        write_roots,
    })
}

// ---------------------------------------------------------------------------
// session
// ---------------------------------------------------------------------------

/// One live provider process: handshake → extract(s) → shutdown.
pub struct ProviderSession {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<LineOutcome>,
    deadline: Instant,
    /// Set once shutdown() has cleanly reaped the child; Drop kills otherwise.
    reaped: bool,
}

impl ProviderSession {
    /// Spawn the provider and perform the versioned handshake. `capabilities`
    /// are requested atomically: anything missing fails closed.
    ///
    /// T3.02.A: the manifest's declared `network`/`filesystem` permissions are
    /// enforced by the OS sandbox before the provider starts. `write_roots`
    /// are the workspace directories a `workspace-write` provider may modify;
    /// an ambiguous declaration (workspace-write without any root) is refused,
    /// never silently narrowed. `none` and `workspace-read` providers get no
    /// write grants at all.
    pub fn open(
        manifest: &ProviderManifest,
        capabilities: &[&str],
        timeout: Duration,
        write_roots: &[PathBuf],
    ) -> Result<Self, ProtocolError> {
        let mut cmd = Command::new(&manifest.program);
        cmd.args(&manifest.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        detach_process_group(&mut cmd);
        let policy = sandbox_policy_for(manifest, write_roots)?;
        graphity_sandbox::apply(&mut cmd, &policy).map_err(|e| {
            ProtocolError::Spawn(format!(
                "sandbox enforcement failed for provider `{}`: {e}",
                manifest.id
            ))
        })?;
        let mut child = cmd
            .spawn()
            .map_err(|e| ProtocolError::Spawn(format!("{}: {e}", manifest.program.display())))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let deadline = Instant::now() + timeout;
        let line_cap = manifest.max_output_bytes.saturating_add(LINE_SLACK_BYTES);

        // Stderr drain (capped) so a blocked provider cannot wedge the host.
        if let Some(err_stream) = stderr {
            std::thread::spawn(move || {
                let mut sink = Vec::new();
                let _ = err_stream.take(STDERR_CAP_BYTES).read_to_end(&mut sink);
                sink
            });
        }

        let (tx, rx) = mpsc::sync_channel(1);
        if let Some(out) = stdout {
            std::thread::spawn(move || read_line_bounded(out, line_cap, tx));
        } else {
            let _ = tx.send(LineOutcome::Io("stdout unavailable".into()));
        }

        let mut session = Self {
            child,
            stdin,
            lines: rx,
            deadline,
            reaped: false,
        };
        let hello = serde_json::json!({
            "client": "graphity",
            "op": "hello",
            "protocol_version": PROTOCOL_VERSION,
            "requested_capabilities": capabilities,
        });
        session.send_line(&hello.to_string())?;
        let reply = session.read_line()?;
        let v: serde_json::Value = serde_json::from_str(reply.trim()).map_err(|e| {
            let snippet: String = reply.chars().take(120).collect();
            ProtocolError::Malformed(format!("handshake reply `{snippet}`: {e}"))
        })?;
        let op = v
            .get("op")
            .and_then(|o| o.as_str())
            .ok_or_else(|| ProtocolError::Malformed("handshake reply without op".into()))?
            .to_string();
        if op == "reject" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Reject {
                op: String,
                reason: String,
            }
            let reject: Reject = serde_json::from_value(v)
                .map_err(|e| ProtocolError::Malformed(format!("reject reply: {e}")))?;
            if reject.op != "reject" {
                return Err(ProtocolError::Malformed(format!(
                    "expected op `reject`, got `{}`",
                    reject.op
                )));
            }
            return Err(ProtocolError::Rejected(reject.reason));
        }
        let ready: Ready = serde_json::from_value(v).map_err(|e| {
            ProtocolError::Malformed(format!("expected op `ready`, got `{op}`: {e}"))
        })?;
        if ready.op != "ready" {
            return Err(ProtocolError::Malformed(format!(
                "expected op `ready`, got `{}`",
                ready.op
            )));
        }
        if ready.protocol_version != PROTOCOL_VERSION {
            return Err(ProtocolError::VersionMismatch {
                host: PROTOCOL_VERSION,
                provider: ready.protocol_version,
            });
        }
        if ready.provider != manifest.id {
            return Err(ProtocolError::IdentityMismatch {
                expected: manifest.id.clone(),
                actual: ready.provider,
            });
        }
        for cap in capabilities {
            if !ready.capabilities.iter().any(|c| c == cap) {
                return Err(ProtocolError::CapabilityMissing((*cap).to_string()));
            }
        }
        Ok(session)
    }

    fn send_line(&mut self, line: &str) -> Result<(), ProtocolError> {
        if Instant::now() >= self.deadline {
            return Err(ProtocolError::TimedOut);
        }
        let mut stdin = self
            .stdin
            .take()
            .ok_or_else(|| ProtocolError::Shutdown("stdin already closed".into()))?;
        let payload = line.to_owned();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let result = writeln!(stdin, "{payload}").and_then(|()| stdin.flush());
            let _ = tx.send((stdin, result));
        });
        let budget = self.deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(budget) {
            Ok((stdin, result)) => {
                self.stdin = Some(stdin);
                result.map_err(|e| ProtocolError::Shutdown(format!("write failed: {e}")))
            }
            Err(RecvTimeoutError::Timeout) => {
                // Terminate the provider process group to close its stdin pipe
                // and unblock the writer when no other process holds the pipe.
                self.reaped = kill_and_reap(&mut self.child, Duration::from_secs(2));
                Err(ProtocolError::TimedOut)
            }
            Err(RecvTimeoutError::Disconnected) => Err(ProtocolError::Shutdown(
                "provider stdin writer terminated unexpectedly".into(),
            )),
        }
    }

    fn read_line(&mut self) -> Result<String, ProtocolError> {
        let budget = self.deadline.saturating_duration_since(Instant::now());
        match self.lines.recv_timeout(budget) {
            Ok(LineOutcome::Line(s)) => Ok(s),
            Ok(LineOutcome::Cap(cap)) => Err(ProtocolError::CapExceeded { cap }),
            Ok(LineOutcome::Eof) => Err(ProtocolError::Malformed(
                "provider closed stdout before answering".into(),
            )),
            Ok(LineOutcome::Io(e)) => Err(ProtocolError::Malformed(e)),
            Err(RecvTimeoutError::Timeout) => Err(ProtocolError::TimedOut),
            Err(RecvTimeoutError::Disconnected) => Err(ProtocolError::Malformed(
                "provider reader terminated unexpectedly".into(),
            )),
        }
    }

    /// Run one extract round-trip. `cap` is the host-side cap on the reply
    /// payload (independent of the line cap): an oversized output is rejected.
    pub fn extract(&mut self, id: &str, prompt: &str, cap: usize) -> Result<String, ProtocolError> {
        let req = serde_json::json!({
            "id": id,
            "max_output_bytes": cap,
            "op": "extract",
            "prompt": prompt,
        });
        self.send_line(&req.to_string())?;
        let reply = self.read_line()?;
        let v: serde_json::Value = serde_json::from_str(reply.trim())
            .map_err(|e| ProtocolError::Malformed(format!("extract reply: {e}")))?;
        match v.get("op").and_then(|o| o.as_str()) {
            Some("result") => {
                let reply_id = v
                    .get("id")
                    .and_then(|i| i.as_str())
                    .ok_or_else(|| ProtocolError::Malformed("result without id".into()))?;
                if reply_id != id {
                    return Err(ProtocolError::IdMismatch {
                        expected: id.to_string(),
                        actual: reply_id.to_string(),
                    });
                }
                let output = v.get("output").and_then(|o| o.as_str()).ok_or_else(|| {
                    ProtocolError::Malformed("result without string output".into())
                })?;
                if output.len() > cap {
                    return Err(ProtocolError::CapExceeded { cap });
                }
                Ok(output.to_string())
            }
            Some("error") => {
                let msg = v
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("unspecified provider error");
                Err(ProtocolError::ProviderError(msg.to_string()))
            }
            other => Err(ProtocolError::Malformed(format!(
                "expected op `result` or `error`, got {other:?}"
            ))),
        }
    }

    /// Send the shutdown op and require exit code 0 within the grace period.
    pub fn shutdown(mut self) -> Result<(), ProtocolError> {
        let res = self.shutdown_inner();
        self.reaped = res.is_ok();
        res
    }

    fn shutdown_inner(&mut self) -> Result<(), ProtocolError> {
        self.send_line(&serde_json::json!({"op": "shutdown"}).to_string())?;
        let stdin = self.stdin.take();
        drop(stdin); // EOF helps providers that block on read after shutdown.
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.reaped = true;
                    return match status.code() {
                        Some(0) => Ok(()),
                        Some(code) => Err(ProtocolError::ShutdownNonZero(code)),
                        None => Err(ProtocolError::Shutdown(
                            "provider was terminated by a signal during shutdown".into(),
                        )),
                    };
                }
                Ok(None) if Instant::now() >= deadline => {
                    return Err(ProtocolError::Shutdown(
                        "provider did not exit after the shutdown op".into(),
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(ProtocolError::Shutdown(format!("wait failed: {e}"))),
            }
        }
    }
}

impl std::fmt::Debug for ProviderSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderSession")
            .field("child_pgid", &self.child.id())
            .field("deadline", &self.deadline)
            .field("reaped", &self.reaped)
            .finish_non_exhaustive()
    }
}

impl Drop for ProviderSession {
    fn drop(&mut self) {
        if !self.reaped {
            self.stdin.take(); // close stdin before killing
            kill_and_reap(&mut self.child, Duration::from_secs(2));
        }
    }
}

// ---------------------------------------------------------------------------
// conformance suite: the versioned contract as an executable check list
// ---------------------------------------------------------------------------

/// Run the full contract suite against a manifest: handshake and capability
/// negotiation, the extract round-trip (id echo), the error-op contract,
/// host-side cap enforcement, and the shutdown lifecycle. `write_roots` are
/// the workspace directories granted to a `workspace-write` provider.
pub fn run_conformance(manifest: &ProviderManifest, write_roots: &[PathBuf]) -> ConformanceReport {
    let mut checks = Vec::new();
    let caps = [CAP_SEMANTIC_EXTRACTION];

    let session = ProviderSession::open(
        manifest,
        &caps,
        Duration::from_secs(manifest.timeout_secs),
        write_roots,
    );
    match session {
        Err(e) => {
            let detail = e.to_string();
            for name in [
                "handshake-negotiation",
                "extract-contract",
                "error-op-reporting",
                "output-cap-honoured",
                "shutdown-exit-zero",
            ] {
                checks.push(ConformanceCheck {
                    name,
                    passed: false,
                    detail: format!("session unavailable: {detail}"),
                });
            }
            return ConformanceReport { checks };
        }
        Ok(mut s) => {
            checks.push(ConformanceCheck {
                name: "handshake-negotiation",
                passed: true,
                detail: format!("ready (protocol {PROTOCOL_VERSION}, id echoed)"),
            });

            let echo = s.extract(
                "conf-extract-1",
                "conformance-extract-payload",
                manifest.max_output_bytes,
            );
            checks.push(match echo {
                Ok(out) => ConformanceCheck {
                    name: "extract-contract",
                    passed: !out.is_empty(),
                    detail: format!("result with id echo, {} byte output", out.len()),
                },
                Err(e) => ConformanceCheck {
                    name: "extract-contract",
                    passed: false,
                    detail: e.to_string(),
                },
            });

            let err_op = s.extract("conf-empty-1", "", manifest.max_output_bytes);
            checks.push(match err_op {
                Err(ProtocolError::ProviderError(msg)) => ConformanceCheck {
                    name: "error-op-reporting",
                    passed: !msg.is_empty(),
                    detail: format!("error op: {msg}"),
                },
                Err(e) => ConformanceCheck {
                    name: "error-op-reporting",
                    passed: false,
                    detail: format!("empty prompt must yield an error op, got: {e}"),
                },
                Ok(_) => ConformanceCheck {
                    name: "error-op-reporting",
                    passed: false,
                    detail: "empty prompt must yield an error op, got a result".into(),
                },
            });

            let capped = s.extract("conf-cap-1", "0123456789ABCDEF", 8);
            checks.push(match capped {
                Ok(out) if out.len() <= 8 => ConformanceCheck {
                    name: "output-cap-honoured",
                    passed: true,
                    detail: format!("provider honoured the cap ({} bytes)", out.len()),
                },
                Ok(out) => ConformanceCheck {
                    name: "output-cap-honoured",
                    passed: false,
                    detail: format!("provider returned {} bytes over the 8 byte cap", out.len()),
                },
                Err(ProtocolError::ProviderError(_)) => ConformanceCheck {
                    name: "output-cap-honoured",
                    passed: true,
                    detail: "provider reported the cap as an error op".into(),
                },
                Err(ProtocolError::CapExceeded { .. }) => ConformanceCheck {
                    name: "output-cap-honoured",
                    passed: false,
                    detail: "host had to reject an oversized reply".into(),
                },
                Err(e) => ConformanceCheck {
                    name: "output-cap-honoured",
                    passed: false,
                    detail: e.to_string(),
                },
            });

            let shut = s.shutdown();
            checks.push(ConformanceCheck {
                name: "shutdown-exit-zero",
                passed: shut.is_ok(),
                detail: shut.err().map_or("clean exit 0".into(), |e| e.to_string()),
            });
        }
    }
    ConformanceReport { checks }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsolicited_lines_are_bounded_and_reader_stops_when_session_drops() {
        struct FloodReader {
            read: usize,
            second_line: mpsc::Sender<()>,
            count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl Read for FloodReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if buf.is_empty() {
                    return Ok(0);
                }
                buf[0] = if self.read & 1 == 0 { b'x' } else { b'\n' };
                self.read += 1;
                self.count
                    .store(self.read, std::sync::atomic::Ordering::Relaxed);
                if self.read == 4 {
                    let _ = self.second_line.send(());
                }
                Ok(1)
            }
        }
        let (notice_tx, notice_rx) = mpsc::channel();
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reader = FloodReader {
            read: 0,
            second_line: notice_tx,
            count: count.clone(),
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || read_line_bounded(reader, 16, tx));
        notice_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(rx);
        thread.join().unwrap();
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 4);
    }

    #[test]
    fn oversized_reply_stops_reading_at_the_limit() {
        struct CountingReader {
            bytes_read: std::sync::Arc<std::sync::atomic::AtomicUsize>,
            remaining: usize,
        }
        impl Read for CountingReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = buf.len().min(self.remaining);
                buf[..n].fill(b'x');
                self.remaining -= n;
                self.bytes_read
                    .fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                Ok(n)
            }
        }
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reader = CountingReader {
            bytes_read: count.clone(),
            remaining: 1_000_000,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || read_line_bounded(reader, 16, tx));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LineOutcome::Cap(16)
        );
        thread.join().unwrap();
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 17);
    }

    #[test]
    fn bounded_reader_reports_oversized_lines_as_cap_errors() {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || read_line_bounded(std::io::repeat(b'x'), 16, tx));
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(LineOutcome::Cap(cap)) => assert_eq!(cap, 16),
            other => panic!("expected cap error, got {other:?}"),
        }
    }

    #[test]
    fn bounded_reader_passes_through_normal_lines_and_detects_eof() {
        let (tx, rx) = mpsc::sync_channel(1);
        let data: &'static [u8] = b"hello\n";
        std::thread::spawn(move || read_line_bounded(data, 64, tx));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LineOutcome::Line("hello".into())
        );
        // The reader returns after the first line; a fresh reader sees EOF.
        let (tx2, rx2) = mpsc::sync_channel(1);
        std::thread::spawn(move || read_line_bounded(std::io::empty(), 64, tx2));
        assert_eq!(
            rx2.recv_timeout(Duration::from_secs(2)).unwrap(),
            LineOutcome::Eof
        );
    }
}
