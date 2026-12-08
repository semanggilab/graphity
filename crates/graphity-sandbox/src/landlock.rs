//! Linux write-boundary enforcement via Landlock.
//!
//! A ruleset is created that *handles* every filesystem write access class the
//! kernel supports (for the negotiated ABI), grants none of them, and — when
//! write roots are declared — adds `PATH_BENEATH` rules allowing exactly those
//! accesses beneath each root. After `landlock_restrict_self`, the worker can
//! no longer create, modify, truncate, link or remove files anywhere else.
//!
//! Read access is deliberately not handled: Landlock cannot restrict reads,
//! and workers must be able to load their own binaries and libraries. The
//! manifest's read distinction stays a documented declaration.
//!
//! Requires Linux ≥ 5.13 (Landlock ABI 1); REFER needs ABI 2, TRUNCATE needs
//! ABI 3. Older kernels make this module report `Unsupported` and the caller
//! fails closed instead of starting an unconfined worker.

use std::ffi::{c_int, c_long, c_ulong, c_void, CString};
use std::path::{Path, PathBuf};

use super::SandboxError;

// Landlock syscalls share one number across architectures (added long after
// the syscall-numbering schemes diverged).
const SYS_LANDLOCK_CREATE_RULESET: c_long = 444;
const SYS_LANDLOCK_ADD_RULE: c_long = 445;
const SYS_LANDLOCK_RESTRICT_SELF: c_long = 446;

/// `LANDLOCK_CREATE_RULESET_VERSION`: probe the supported ABI version.
const CREATE_RULESET_VERSION: c_ulong = 1 << 0;

/// `LANDLOCK_RULE_PATH_BENEATH`.
const RULE_PATH_BENEATH: c_int = 1;

// Landlock filesystem access bits (uapi/linux/landlock.h). The v1 base covers
// every write-mutating access the first ABI knew; REFER and TRUNCATE extend
// it from ABI 2 and ABI 3.
pub(super) const ACCESS_WRITE_FILE: u64 = 1 << 1;
const ACCESS_REMOVE_DIR: u64 = 1 << 4;
const ACCESS_REMOVE_FILE: u64 = 1 << 5;
const ACCESS_MAKE_CHAR: u64 = 1 << 6;
const ACCESS_MAKE_DIR: u64 = 1 << 7;
const ACCESS_MAKE_FIFO: u64 = 1 << 8;
const ACCESS_MAKE_SOCK: u64 = 1 << 9;
const ACCESS_MAKE_REG: u64 = 1 << 10;
const ACCESS_MAKE_TRANS: u64 = 1 << 11;
const ACCESS_MAKE_CTRL: u64 = 1 << 12;
pub(super) const ACCESS_REFER: u64 = 1 << 13;
pub(super) const ACCESS_TRUNCATE: u64 = 1 << 14;

/// Write accesses known to Landlock ABI 1.
pub(super) const WRITE_ACCESS_V1: u64 = ACCESS_WRITE_FILE
    | ACCESS_REMOVE_DIR
    | ACCESS_REMOVE_FILE
    | ACCESS_MAKE_CHAR
    | ACCESS_MAKE_DIR
    | ACCESS_MAKE_FIFO
    | ACCESS_MAKE_SOCK
    | ACCESS_MAKE_REG
    | ACCESS_MAKE_TRANS
    | ACCESS_MAKE_CTRL;

/// Open flags for rule parent descriptors: `O_PATH | O_CLOEXEC`.
const OPEN_PATH_CLOEXEC: c_int = libc::O_PATH | libc::O_CLOEXEC;

/// Kernel ≥ 5.13 is required; report anything else as unsupported so the
/// caller refuses to start the worker.
pub(super) fn supported() -> Result<(), SandboxError> {
    abi_version().map(|_| ())
}

fn abi_version() -> Result<u64, SandboxError> {
    #[allow(unsafe_code)] // raw landlock ABI probe; passing a null attribute
    // with the VERSION flag is the documented way to read the ABI version.
    let version = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            0 as c_ulong, // NULL attr
            0 as c_ulong, // size 0
            CREATE_RULESET_VERSION,
        )
    };
    if version < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            // ENOSYS / EOPNOTSUPP: Landlock missing or disabled.
            Some(libc::ENOSYS) | Some(libc::EOPNOTSUPP) | Some(libc::EINVAL) => {
                Err(SandboxError::Unsupported(format!(
                    "Landlock unavailable (kernel must be >= 5.13): {err}"
                )))
            }
            _ => Err(SandboxError::Apply(format!(
                "Landlock ABI probe failed: {err}"
            ))),
        };
    }
    u64::try_from(version)
        .map_err(|e| SandboxError::Apply(format!("Landlock ABI version out of range: {e}")))
}

/// Allowed-access bitmask for the running kernel's ABI.
fn handled_write_accesses(abi: u64) -> u64 {
    let mut handled = WRITE_ACCESS_V1;
    if abi >= 2 {
        handled |= ACCESS_REFER;
    }
    if abi >= 3 {
        handled |= ACCESS_TRUNCATE;
    }
    handled
}

/// Restrict the calling process (the forked worker child) so filesystem writes
/// are only permitted beneath `roots` (an empty slice denies writes outright).
pub(super) fn restrict_writes(roots: &[PathBuf]) -> Result<(), SandboxError> {
    let abi = abi_version()?;
    let handled = handled_write_accesses(abi);
    // struct landlock_ruleset_attr grew `handled_access_net` in ABI 4; a
    // pre-ABI-4 kernel rejects the larger size, so the attribute buffer is
    // passed with the size the running kernel expects.
    let attr_size = if abi >= 4 { 16usize } else { 8usize };
    let mut attr = [0u8; 16];
    attr[..8].copy_from_slice(&handled.to_ne_bytes());
    // bytes 8..16 = handled_access_net = 0 (no network handling).

    let rs_fd = create_ruleset(&attr, attr_size)?;
    // /dev/null is a benign sink that POSIX scripts unconditionally redirect
    // to (`2>/dev/null`); denying it would break ordinary workers while
    // providing no persistence surface. Grant only its write bit explicitly.
    add_null_sink_rule(rs_fd)?;
    for root in roots {
        let parent_fd = open_path_fd(root)?;
        add_path_beneath(rs_fd, parent_fd, handled)?;
        // SAFETY-ish close via libc; the rule has already been added.
        #[allow(unsafe_code)] // close(2) on the descriptor opened above.
        unsafe {
            libc::close(parent_fd);
        }
    }

    #[allow(unsafe_code)] // seccomp-style self restriction requires
    // PR_SET_NO_NEW_PRIVS first; restrict_self then applies the ruleset to
    // this process as documented in landlock_restrict_self(2).
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1 as c_ulong, 0, 0, 0) != 0 {
            return Err(SandboxError::Apply(format!(
                "prctl(PR_SET_NO_NEW_PRIVS) failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let rs_arg = u64::try_from(rs_fd)
            .map_err(|e| SandboxError::Apply(format!("Landlock ruleset fd out of range: {e}")))?;
        if libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, rs_arg as c_ulong, 0 as c_ulong) != 0 {
            return Err(SandboxError::Apply(format!(
                "landlock_restrict_self failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        libc::close(rs_fd);
    }
    Ok(())
}

fn create_ruleset(attr: &[u8; 16], size: usize) -> Result<c_int, SandboxError> {
    #[allow(unsafe_code)] // landlock_create_ruleset(2) with the version-sized
    // attribute buffer prepared above; returns a ruleset fd on success.
    let fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            attr.as_ptr() as c_ulong,
            size as c_ulong,
            0 as c_ulong,
        )
    };
    if fd < 0 {
        return Err(SandboxError::Apply(format!(
            "landlock_create_ruleset failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    c_int::try_from(fd)
        .map_err(|e| SandboxError::Apply(format!("Landlock ruleset fd out of range: {e}")))
}

fn open_path_fd(root: &Path) -> Result<c_int, SandboxError> {
    let c_root = CString::new(root.to_string_lossy().as_bytes())
        .map_err(|e| SandboxError::Apply(format!("write root contains NUL: {e}")))?;
    #[allow(unsafe_code)] // open(2) with O_PATH|O_CLOEXEC to obtain the rule
    // parent descriptor; the fd is closed after its rule is added.
    let fd = unsafe { libc::open(c_root.as_ptr(), OPEN_PATH_CLOEXEC) };
    if fd < 0 {
        return Err(SandboxError::Apply(format!(
            "write root {} cannot be opened: {}",
            root.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(fd)
}

/// Grant the write bit on `/dev/null` so stderr/stdout sinks keep working for
/// sandboxed workers. For a non-directory parent only the file-write access is
/// a valid grant; the kernel rejects directory-only bits on file rules.
fn add_null_sink_rule(rs_fd: c_int) -> Result<(), SandboxError> {
    let dev_null = Path::new("/dev/null");
    let parent_fd = match open_path_fd(dev_null) {
        Ok(fd) => fd,
        Err(e) => {
            // /dev/null missing is a broken environment, not a policy issue —
            // keep the write boundary meaningful but report it clearly.
            return Err(SandboxError::Apply(format!(
                "cannot grant /dev/null sink: {e}"
            )));
        }
    };
    let result = add_path_beneath(rs_fd, parent_fd, ACCESS_WRITE_FILE);
    #[allow(unsafe_code)] // close(2) on the descriptor opened above.
    unsafe {
        libc::close(parent_fd);
    }
    result
}

fn add_path_beneath(rs_fd: c_int, parent_fd: c_int, allowed: u64) -> Result<(), SandboxError> {
    // struct landlock_path_beneath_attr { u64 allowed_access; int parent_fd; }
    #[repr(C)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: c_int,
    }
    let rule = PathBeneathAttr {
        allowed_access: allowed,
        parent_fd,
    };
    let rs_arg = u64::try_from(rs_fd)
        .map_err(|e| SandboxError::Apply(format!("Landlock ruleset fd out of range: {e}")))?;
    #[allow(unsafe_code)] // landlock_add_rule(2) for the PATH_BENEATH rule
    // built above, against the ruleset fd created in this child process.
    unsafe {
        if libc::syscall(
            SYS_LANDLOCK_ADD_RULE,
            rs_arg as c_ulong,
            RULE_PATH_BENEATH as c_ulong,
            &rule as *const PathBeneathAttr as *const c_void,
            0 as c_ulong,
        ) != 0
        {
            return Err(SandboxError::Apply(format!(
                "landlock_add_rule failed: {}",
                std::io::Error::last_os_error()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_sizes_track_the_abi() {
        // The net field only exists from ABI 4 on; pre-4 kernels reject the
        // 16-byte attribute.
        assert_eq!(8usize, size_for(1));
        assert_eq!(8usize, size_for(3));
        assert_eq!(16usize, size_for(4));
        assert_eq!(16usize, size_for(5));
    }

    fn size_for(abi: u64) -> usize {
        if abi >= 4 {
            16
        } else {
            8
        }
    }

    #[test]
    fn handled_accesses_extend_monotonically() {
        assert_eq!(handled_write_accesses(1), WRITE_ACCESS_V1);
        assert_eq!(handled_write_accesses(2), WRITE_ACCESS_V1 | ACCESS_REFER);
        assert_eq!(
            handled_write_accesses(3),
            WRITE_ACCESS_V1 | ACCESS_REFER | ACCESS_TRUNCATE
        );
        assert_eq!(
            handled_write_accesses(5),
            handled_write_accesses(3),
            "ABI 4/5 add net handling, not new fs bits we handle"
        );
    }

    #[test]
    fn write_file_bit_is_part_of_the_v1_set() {
        assert_ne!(WRITE_ACCESS_V1 & ACCESS_WRITE_FILE, 0);
    }
}
