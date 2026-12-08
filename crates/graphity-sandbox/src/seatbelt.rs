//! macOS enforcement via Seatbelt (`sandbox_init`).
//!
//! The profile is deny-default with an explicit grant list: nothing is
//! permitted unless listed, so the absence of a `file-write` or `network`
//! grant *is* the enforcement — no reliance on allow/deny precedence for
//! overlapping rules. Workers keep exactly the capabilities they need to run
//! (exec, fork, read files, read sysctl, locale lookup) plus the network and
//! write grants the declared permissions call for.

use std::ffi::{CStr, CString};

use super::{SandboxError, SandboxPolicy};

// `sandbox_init`/`sandbox_free_error` are the documented macOS application
// sandbox entry points (Sandbox.h). The profile is compiled into the calling
// process — here the forked worker child, immediately before exec — so the
// restriction applies to the worker and its descendants only.
#[allow(unsafe_code)]
extern "C" {
    fn sandbox_init(
        profile: *const std::ffi::c_char,
        flags: u64,
        errorbuf: *mut *mut std::ffi::c_char,
    ) -> std::ffi::c_int;
    fn sandbox_free_error(errorbuf: *mut std::ffi::c_char);
}

/// The Seatbelt profile text for `policy`.
///
/// Deny-default with an explicit grant list: nothing is permitted unless
/// listed here, so the absence of a `file-write` or `network` grant *is* the
/// enforcement. Workers keep exactly the capabilities they need to run (exec,
/// fork, read files, read sysctl, mach lookups) plus the network and write
/// grants the declared permissions call for.
///
/// Write roots are canonicalised before they are embedded: Seatbelt matches
/// paths against their canonical form, and macOS spellings like `/var/...`
/// resolve under `/private/var/...` — a non-canonical grant would never match.
pub(super) fn profile_text(policy: &SandboxPolicy) -> Result<String, SandboxError> {
    let mut profile = String::from(
        "(version 1)\n\
         (deny default)\n\
         (allow process-exec*)\n\
         (allow process-fork)\n\
         (allow file-read*)\n\
         (allow sysctl-read)\n\
         (allow mach-lookup)\n\
         (allow file-write* (literal \"/dev/null\"))\n\
         (allow file-ioctl (literal \"/dev/null\"))\n",
    );
    if policy.network {
        profile.push_str("(allow network*)\n");
    }
    for root in &policy.write_roots {
        let canonical = root.canonicalize().map_err(|e| {
            SandboxError::Apply(format!(
                "write root {} cannot be canonicalised: {e}",
                root.display()
            ))
        })?;
        profile.push_str(&format!(
            "(allow file-write* (subpath \"{}\"))\n",
            escape(canonical.to_string_lossy().as_ref())
        ));
    }
    Ok(profile)
}

/// Seatbelt strings escape backslash and double quote.
fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

/// Compile and apply the profile to the calling process (the worker child).
pub(super) fn sandbox_this(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let profile = CString::new(profile_text(policy)?)
        .map_err(|e| SandboxError::Apply(format!("profile contains NUL: {e}")))?;
    #[allow(unsafe_code)] // see FFI declaration above; sandbox_init applies the
    // compiled profile to this process and returns an allocated error string
    // on failure, which must be released with sandbox_free_error.
    unsafe {
        let mut error_buf: *mut std::ffi::c_char = std::ptr::null_mut();
        if sandbox_init(profile.as_ptr(), 0, &mut error_buf) != 0 {
            let detail = if error_buf.is_null() {
                "sandbox_init failed without a reason".to_string()
            } else {
                let msg = CStr::from_ptr(error_buf).to_string_lossy().into_owned();
                sandbox_free_error(error_buf);
                msg
            };
            return Err(SandboxError::Apply(format!("seatbelt: {detail}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_quotes_and_backslashes_in_subpaths() {
        assert_eq!(escape(r#"a"b\c"#), r#"a\"b\\c"#);
    }

    #[test]
    fn deny_default_profile_stays_executable_for_plain_workers() {
        let profile = profile_text(&SandboxPolicy::deny_all()).unwrap();
        // A worker must still exec, fork, read its own binary/libs, use
        // stdin/stdout pipes and the /dev/null sink; real file writes and
        // network are ungranted.
        assert!(profile.contains("(allow process-exec*)"));
        assert!(profile.contains("(allow process-fork)"));
        assert!(profile.contains("(allow file-read*)"));
        assert!(profile.contains("(allow file-write* (literal \"/dev/null\"))"));
        assert!(!profile.contains("(allow network*)"));
        assert!(!profile.contains("subpath"));
    }

    #[test]
    fn write_roots_are_canonicalised_into_the_profile() {
        // macOS spellings like /tmp (a symlink to /private/tmp) must be
        // canonicalised, or the subpath grant never matches a real write.
        let root =
            std::env::temp_dir().join(format!("graphity-sandbox-canonical-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let canonical = root.canonicalize().unwrap();
        let policy = SandboxPolicy {
            network: true,
            write_roots: vec![root.clone()],
        };
        let profile = profile_text(&policy).unwrap();
        assert!(profile.contains("(allow network*)"));
        assert!(
            profile.contains(&format!(
                "(allow file-write* (subpath \"{}\"))",
                canonical.to_string_lossy()
            )),
            "profile must embed the canonical root: {profile}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_write_roots_fail_closed() {
        let policy = SandboxPolicy {
            network: false,
            write_roots: vec![std::path::PathBuf::from(
                "/nonexistent/graphity-sandbox-root-9z",
            )],
        };
        match profile_text(&policy) {
            Err(SandboxError::Apply(msg)) => {
                assert!(msg.contains("canonicalised"), "{msg}");
            }
            other => panic!("expected an Apply error, got {other:?}"),
        }
    }
}
