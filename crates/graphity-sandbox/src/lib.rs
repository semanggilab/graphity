//! T3.02.A — OS-level enforcement of declared provider permissions (R20).
//!
//! Providers are third-party worker programs. Their manifests *declare*
//! `network` and `filesystem` permissions; this crate makes those declarations
//! binding at spawn time from a `pre_exec` hook, so the enforcement applies to
//! the worker process (and its children), never to Graphity itself:
//!
//! * `network = false` — the worker cannot create INET/INET6 sockets
//!   (macOS: Seatbelt deny-default profile without a network grant;
//!   Linux: seccomp filter returning `EPERM` for `socket`/`socketpair` on
//!   INET/INET6 domains).
//! * `write_roots` empty — the worker cannot create, modify, truncate, link or
//!   remove files anywhere (macOS: no `file-write` grant in the profile;
//!   Linux: Landlock ruleset that handles every write access class and grants
//!   none).
//! * `write_roots` non-empty — writes are permitted only beneath those roots
//!   (macOS: explicit `file-write*` `subpath` grants; Linux: Landlock
//!   `PATH_BENEATH` rules for each root).
//!
//! Everything fails closed: when a required restriction cannot be enforced on
//! the current platform or kernel, [`apply`] returns an error and the caller
//! must refuse to start the worker rather than run it unsandboxed. Read access
//! is intentionally unrestricted on every platform (a worker must be able to
//! load its own binary and shared libraries); the manifest's
//! `workspace-read`/`none` *read* distinction therefore stays a documented
//! declaration, not an enforced boundary — see the security threat model.
//!
//! `unsafe` is contained in the per-platform FFI call sites, each with a
//! scoped allow and justification; every public entry point is safe.

use std::path::PathBuf;

/// Declared worker permissions, in the enforceable shape the host passes to
/// [`apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPolicy {
    /// `true` = the worker may open network connections; `false` = enforced
    /// offline (INET/INET6 socket creation returns `EPERM` / is denied).
    pub network: bool,
    /// Directories beneath which the worker may create or modify files.
    /// An empty list means the worker may not write files at all.
    pub write_roots: Vec<PathBuf>,
}

impl SandboxPolicy {
    /// Fully restricted: no network, no filesystem writes.
    pub fn deny_all() -> Self {
        Self {
            network: false,
            write_roots: Vec::new(),
        }
    }
}

/// Why the sandbox could not be honoured. Both variants are fatal for the
/// worker: Graphity never falls back to running a worker without enforcement
/// for a permission it declared.
#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    /// The platform/kernel cannot enforce a required restriction at all
    /// (missing Seatbelt/Landlock/seccomp support, unsupported architecture).
    #[error("cannot enforce the declared permissions on this platform: {0}")]
    Unsupported(String),
    /// The mechanism exists but the enforcement setup failed (bad root path,
    /// rejected profile, kernel refusal). The worker was not started.
    #[error("sandbox could not be applied: {0}")]
    Apply(String),
}

/// Install enforcement of `policy` on the child that `cmd` is about to spawn.
///
/// The hook runs in the forked child immediately before `exec`; if it fails,
/// `cmd.spawn()` reports the error and the worker never starts.
pub fn apply(cmd: &mut std::process::Command, policy: &SandboxPolicy) -> Result<(), SandboxError> {
    #[cfg(unix)]
    {
        platform::apply(cmd, policy)
    }
    #[cfg(not(unix))]
    {
        let _ = (cmd, policy);
        Err(SandboxError::Unsupported(
            "sandbox enforcement is implemented for unix platforms only".into(),
        ))
    }
}

#[cfg(unix)]
mod platform {
    use super::{SandboxError, SandboxPolicy};

    pub(super) fn apply(
        cmd: &mut std::process::Command,
        policy: &SandboxPolicy,
    ) -> Result<(), SandboxError> {
        // Fail fast on unsupported platforms before registering the hook.
        #[cfg(target_os = "linux")]
        {
            if !policy.network {
                super::seccomp::socket_table()?;
            }
            super::landlock::supported()?;
        }
        let policy = policy.clone();
        #[allow(unsafe_code)] // std pre_exec requires a closure over unsafe: the
        // closure runs in the forked child before exec and must only call
        // async-signal-safe operations; the platform installers below use
        // exactly the documented enforcement syscalls and never touch the
        // parent's allocator state beyond their own setup.
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(move || {
                sandbox_this(&policy).map_err(|e| std::io::Error::other(e.to_string()))
            });
        }
        Ok(())
    }

    /// Runs inside the forked child, immediately before exec.
    fn sandbox_this(policy: &SandboxPolicy) -> Result<(), SandboxError> {
        #[cfg(target_os = "macos")]
        {
            super::seatbelt::sandbox_this(policy)
        }
        #[cfg(target_os = "linux")]
        {
            if !policy.network {
                super::seccomp::deny_inet_sockets()?;
            }
            // Write boundary applies to every policy: empty roots = no writes,
            // non-empty = writes only beneath the roots.
            super::landlock::restrict_writes(&policy.write_roots)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = policy;
            Err(SandboxError::Unsupported(format!(
                "no sandbox enforcement for {}",
                std::env::consts::OS
            )))
        }
    }
}

#[cfg(target_os = "macos")]
mod seatbelt;

#[cfg(target_os = "linux")]
mod landlock;

#[cfg(target_os = "linux")]
mod seccomp;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn deny_all_profile_grants_only_benign_capabilities() {
        let profile = seatbelt::profile_text(&SandboxPolicy::deny_all()).unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(allow file-read*)"));
        assert!(profile.contains("(allow process-exec*)"));
        assert!(!profile.contains("(allow network*)"));
        // No write grants except the /dev/null sink.
        assert!(!profile.contains("subpath"));
        assert!(profile.contains("(literal \"/dev/null\")"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn permissive_profile_lists_network_and_granted_write_roots() {
        let root = std::env::temp_dir().join(format!(
            "graphity-sandbox-lib-profile-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let canonical = root.canonicalize().unwrap();
        let policy = SandboxPolicy {
            network: true,
            write_roots: vec![root],
        };
        let profile = seatbelt::profile_text(&policy).unwrap();
        assert!(profile.contains("(allow network*)"));
        assert!(
            profile.contains(&format!(
                "(allow file-write* (subpath \"{}\"))",
                canonical.to_string_lossy()
            )),
            "profile must embed the canonical root: {profile}"
        );
        std::fs::remove_dir_all(canonical).ok();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn seccomp_table_exists_for_release_architectures() {
        // The release matrix builds x86_64 and aarch64; the table must resolve
        // on both, and the probe must fail closed elsewhere.
        match seccomp::socket_table() {
            Ok((socket, socketpair, _arch)) => {
                assert!(socket > 0 && socketpair > 0);
            }
            Err(SandboxError::Unsupported(msg)) => {
                assert!(msg.contains("arch"), "unexpected message: {msg}");
            }
            Err(e) => panic!("unexpected error: {e}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn landlock_write_access_bitmask_stays_within_v1_plus_known_extensions() {
        let v1 = landlock::WRITE_ACCESS_V1;
        assert_eq!(
            v1 & u64::from(landlock::ACCESS_WRITE_FILE),
            landlock::ACCESS_WRITE_FILE
        );
        // Refer/Truncate are ABI 2/3 extensions and must never be part of the
        // v1-only base set.
        assert_eq!(v1 & landlock::ACCESS_REFER, 0);
        assert_eq!(v1 & landlock::ACCESS_TRUNCATE, 0);
    }

    #[test]
    fn deny_all_is_fully_restricted() {
        let p = SandboxPolicy::deny_all();
        assert!(!p.network);
        assert!(p.write_roots.is_empty());
    }
}
