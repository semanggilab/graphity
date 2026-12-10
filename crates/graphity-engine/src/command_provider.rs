//! T1.06.A gap closure: a bounded subprocess [`SemanticProvider`].
//!
//! The prompt is written to the worker's stdin; stdout is the reply. The worker
//! runs with a **cleared environment** (no inherited secrets; only `PATH` and
//! `HOME` are re-provided, #272), in its own process group, with a hard
//! wall-clock timeout (the whole group is killed), a stdout cap and a stderr
//! cap. The program must be an absolute path (no PATH lookup). Stderr is
//! truncated and never contains the prompt. This is the seam for a pinned
//! Graphify worker once it has been audited.
//!
//! T3.02.A: the declared permissions are enforced by the OS sandbox
//! (`graphity-sandbox`) before the worker starts. `network = false` denies
//! INET/INET6 socket creation (Seatbelt / seccomp); `write_roots` bounds every
//! filesystem write (Seatbelt subpath grants / Landlock). Enforcement fails
//! closed: when the platform cannot honour a restriction, the worker is not
//! started at all.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::proc::{detach_process_group, kill_and_reap};
use crate::semantic_adapter::{ProviderError, SemanticProvider};

const STDERR_CAP: usize = 4096;

#[derive(Debug, Clone)]
pub struct CommandProvider {
    pub id: String,
    pub model: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Content leaves the machine (or may): the adapter denies it by default.
    pub external: bool,
    pub max_output_bytes: usize,
    /// Declared network permission; `false` is enforced by the OS sandbox.
    pub network: bool,
    /// Directories the worker may write files under; empty means no writes.
    /// Enforced by the OS sandbox.
    pub write_roots: Vec<PathBuf>,
}

impl SemanticProvider for CommandProvider {
    fn id(&self) -> &str {
        &self.id
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn is_external(&self) -> bool {
        self.external
    }

    fn complete(&self, prompt: &str, timeout: Duration) -> Result<String, ProviderError> {
        if !self.program.is_absolute() {
            return Err(ProviderError::Failed(
                "worker program must be an absolute path".into(),
            ));
        }
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args)
            .env_clear()
            // Cleared on purpose (no inherited secrets). Only PATH and HOME are
            // re-provided so script workers can locate backend binaries and
            // their own config (#272); everything else stays unset.
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", std::env::var("HOME").unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        detach_process_group(&mut cmd);
        // T3.02.A: OS enforcement of the declared permissions. Failure is
        // fatal and precedes the spawn, so a worker never runs unconfined.
        graphity_sandbox::apply(
            &mut cmd,
            &graphity_sandbox::SandboxPolicy {
                network: self.network,
                write_roots: self.write_roots.clone(),
            },
        )
        .map_err(|e| {
            ProviderError::Failed(format!(
                "sandbox enforcement failed for worker `{}`: {e}",
                self.id
            ))
        })?;
        let mut child = cmd
            .spawn()
            .map_err(|e| ProviderError::Failed(format!("cannot start worker: {e}")))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let data = prompt.as_bytes().to_vec();
        let writer = std::thread::spawn(move || {
            if let Some(mut s) = stdin {
                let _ = s.write_all(&data); // worker may exit early; not an error here
            }
        });
        let cap = self.max_output_bytes;
        let out_t = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(o) = stdout {
                let _ = o.take(cap as u64 + 1).read_to_end(&mut buf);
            }
            buf
        });
        let err_t = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(e) = stderr {
                let _ = e.take(STDERR_CAP as u64).read_to_end(&mut buf);
            }
            buf
        });
        let deadline = Instant::now() + timeout;
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if Instant::now() >= deadline => {
                    timed_out = true;
                    kill_and_reap(&mut child, Duration::from_secs(2));
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => {
                    kill_and_reap(&mut child, Duration::from_secs(2));
                    return Err(ProviderError::Failed(format!("wait failed: {e}")));
                }
            }
        };
        let _ = writer.join();
        let out = out_t.join().unwrap_or_default();
        let err = err_t.join().unwrap_or_default();
        if timed_out {
            return Err(ProviderError::Failed(
                "worker timed out and was killed".into(),
            ));
        }
        // Oversize first: the reader stops at cap+1, so the worker may die of
        // SIGPIPE and exit non-zero; that must still be reported as the cap error.
        if out.len() > cap {
            return Err(ProviderError::Failed(
                "worker output exceeded the cap".into(),
            ));
        }
        let ok = status.is_some_and(|s| s.success());
        if !ok {
            // T3.02 — provider stderr is untrusted third-party output that
            // may quote prompt content; it never reaches a Graphity log
            // unredacted.
            let raw: String = String::from_utf8_lossy(&err).chars().take(200).collect();
            let msg = crate::redact::redact(&raw);
            return Err(ProviderError::Failed(format!(
                "worker failed: {}",
                msg.text
            )));
        }
        String::from_utf8(out)
            .map_err(|_| ProviderError::Failed("worker output is not UTF-8".into()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> CommandProvider {
        CommandProvider {
            id: "cmd".into(),
            model: "m".into(),
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            external: false,
            max_output_bytes: 1024,
            network: false,
            write_roots: Vec::new(),
        }
    }
    const T: Duration = Duration::from_secs(5);

    #[test]
    fn round_trips_prompt_through_stdin_and_stdout() {
        assert_eq!(sh("cat").complete("hello", T).unwrap(), "hello");
    }

    #[test]
    fn environment_is_cleared() {
        std::env::set_var("GRAPHITY_TEST_SECRET", "s3cret");
        let out = sh("echo \"[${GRAPHITY_TEST_SECRET}]\"")
            .complete("", T)
            .unwrap();
        assert_eq!(out.trim(), "[]");
    }

    #[test]
    fn path_and_home_are_provided_but_secrets_are_not() {
        // #272: script workers (e.g. skills/graphity/scripts/semantic-worker.sh)
        // autodetect their backend binary via PATH and read their own config
        // under HOME, so those two must be re-provided after the security
        // env_clear — while nothing else (secrets) may leak through.
        std::env::set_var("GRAPHITY_TEST_SECRET", "s3cret");
        let mut worker = sh(
            "printf 'PATH=%s|HOME=%s|SECRET=[%s]' \"${PATH:-}\" \"${HOME:-}\" \"${GRAPHITY_TEST_SECRET:-}\"",
        );
        worker.max_output_bytes = 64 * 1024; // PATH alone can exceed the 1 KiB default
        let out = worker.complete("", T).unwrap();
        assert!(
            out.contains("SECRET=[]"),
            "secrets must stay cleared: {out}"
        );
        let (path, home) = out.split_once('|').expect("separator in output");
        assert!(
            path.starts_with("PATH=/") && path.len() > "PATH=/".len(),
            "PATH must be provided to the worker: {out}"
        );
        assert!(
            home.starts_with("HOME=/") && home.len() > "HOME=/".len(),
            "HOME must be provided to the worker: {out}"
        );
    }

    #[test]
    fn timeout_kills_the_whole_process_group() {
        let t = Instant::now();
        let err = sh("sleep 30 & sleep 30; wait")
            .complete("", Duration::from_millis(200))
            .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn failure_and_oversize_and_non_utf8_are_errors() {
        let e = sh("echo boom >&2; exit 3").complete("", T).unwrap_err();
        assert!(e.to_string().contains("boom"));
        let mut big = sh("head -c 5000 /dev/zero | tr '\\0' a");
        big.max_output_bytes = 100;
        assert!(big.complete("", T).unwrap_err().to_string().contains("cap"));
        assert!(sh("printf '\\377\\376'")
            .complete("", T)
            .unwrap_err()
            .to_string()
            .contains("UTF-8"));
    }

    #[test]
    fn relative_program_and_missing_program_are_rejected() {
        let mut p = sh("true");
        p.program = PathBuf::from("sh");
        assert!(p
            .complete("", T)
            .unwrap_err()
            .to_string()
            .contains("absolute"));
        p.program = PathBuf::from("/nonexistent/worker");
        assert!(p
            .complete("", T)
            .unwrap_err()
            .to_string()
            .contains("cannot start"));
    }
}
