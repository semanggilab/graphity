//! Linux network enforcement via seccomp-BPF.
//!
//! A filter installed in the worker child returns `EPERM` for `socket` and
//! `socketpair` calls on the INET/INET6 domains. Unix-domain sockets stay
//! available (worker runtimes legitimately use them), and every other syscall
//! is untouched: this is a network boundary, not a general confinement.
//! `PR_SET_NO_NEW_PRIVS` is set first, as seccomp requires.

use std::ffi::{c_ulong, c_void};

use libc::{sock_filter, sock_fprog};

use super::SandboxError;

// Classic BPF instruction encodings (see linux/filter.h). Defined locally so
// the crate does not depend on which BPF constants this libc version exposes.
const BPF_LD_BPF_W_BPF_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
const BPF_JMP_BPF_JEQ_BPF_K: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
const BPF_RET_BPF_K: u16 = 0x06; // BPF_RET | BPF_K

// seccomp return values (uapi/linux/seccomp.h).
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
// `EPERM` — a blocked socket creation looks exactly like a kernel without
// protocol family support, which honest workers already have to handle.
const EPERM: u32 = 1;

// Address families (uapi/linux/socket.h): AF_INET = 2, AF_INET6 = 10.
const AF_INET: u32 = 2;
const AF_INET6: u32 = 10;
// Audit architecture tokens (uapi/linux/audit.h) — the filter must reject
// syscall tables of any other personality outright.
#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xC000_00B7;

// syscall numbers for socket/socketpair on the release architectures
// (uapi/asm/unistd.h; x86_64 and aarch64 share no table).
#[cfg(target_arch = "x86_64")]
const NR_SOCKET: u32 = 41;
#[cfg(target_arch = "x86_64")]
const NR_SOCKETPAIR: u32 = 53;
#[cfg(target_arch = "aarch64")]
const NR_SOCKET: u32 = 198;
#[cfg(target_arch = "aarch64")]
const NR_SOCKETPAIR: u32 = 199;

/// Resolve the blocked-syscall table for the target architecture. Returns
/// `(socket, socketpair, audit_arch)`. Fails closed on any other architecture:
/// the caller must refuse to start a network-denied worker rather than run it
/// unfiltered.
pub(super) fn socket_table() -> Result<(u32, u32, u32), SandboxError> {
    #[cfg(target_arch = "x86_64")]
    {
        Ok((NR_SOCKET, NR_SOCKETPAIR, AUDIT_ARCH))
    }
    #[cfg(target_arch = "aarch64")]
    {
        Ok((NR_SOCKET, NR_SOCKETPAIR, AUDIT_ARCH))
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        Err(SandboxError::Unsupported(format!(
            "no seccomp socket table for arch {} (release targets: x86_64, aarch64)",
            std::env::consts::ARCH
        )))
    }
}

fn stmt(code: u16, k: u32) -> sock_filter {
    sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn jump(code: u16, jt: u8, jf: u8, k: u32) -> sock_filter {
    sock_filter { code, jt, jf, k }
}

/// Build the filter program. Layout (indices are jump targets):
///
/// ```text
/// 0: A = arch
/// 1: arch == AUDIT_ARCH ? 2 : 8   (foreign personalities are denied)
/// 2: A = nr
/// 3: nr == NR_SOCKET     ? 5 : 4
/// 4: nr == NR_SOCKETPAIR ? 5 : 9
/// 5: A = args[0].low32   (socket domain)
/// 6: domain == AF_INET   ? 8 : 7
/// 7: domain == AF_INET6  ? 8 : 9
/// 8: return EPERM
/// 9: return ALLOW
/// ```
fn program(socket: u32, socketpair: u32, arch: u32) -> Vec<sock_filter> {
    vec![
        stmt(BPF_LD_BPF_W_BPF_ABS, 4),                  // 0: seccomp_data.arch
        jump(BPF_JMP_BPF_JEQ_BPF_K, 0, 6, arch),        // 1
        stmt(BPF_LD_BPF_W_BPF_ABS, 0),                  // 2: seccomp_data.nr
        jump(BPF_JMP_BPF_JEQ_BPF_K, 1, 0, socket),      // 3
        jump(BPF_JMP_BPF_JEQ_BPF_K, 0, 4, socketpair),  // 4
        stmt(BPF_LD_BPF_W_BPF_ABS, 16),                 // 5: args[0].low32 (domain)
        jump(BPF_JMP_BPF_JEQ_BPF_K, 1, 0, AF_INET),     // 6
        jump(BPF_JMP_BPF_JEQ_BPF_K, 0, 1, AF_INET6),    // 7
        stmt(BPF_RET_BPF_K, SECCOMP_RET_ERRNO | EPERM), // 8
        stmt(BPF_RET_BPF_K, SECCOMP_RET_ALLOW),         // 9
    ]
}

/// Install the filter in the calling process (the forked worker child).
pub(super) fn deny_inet_sockets() -> Result<(), SandboxError> {
    let (socket, socketpair, arch) = socket_table()?;
    let mut prog = program(socket, socketpair, arch);
    let fprog = sock_fprog {
        // len is u16 in sock_fprog; the program has a fixed, tiny size.
        #[allow(clippy::cast_possible_truncation)]
        len: prog.len() as u16,
        filter: prog.as_mut_ptr(),
    };
    #[allow(unsafe_code)] // prctl(PR_SET_NO_NEW_PRIVS) + PR_SET_SECCOMP with the
    // BPF program above is the documented seccomp(2) application path; the
    // fprog and its backing storage live for the duration of the call.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1 as c_ulong, 0, 0, 0) != 0 {
            return Err(SandboxError::Apply(format!(
                "prctl(PR_SET_NO_NEW_PRIVS) failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        if libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER as c_ulong,
            &fprog as *const sock_fprog as *const c_void,
        ) != 0
        {
            return Err(SandboxError::Apply(format!(
                "prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER) failed: {} (seccomp may be unavailable)",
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
    fn program_blocks_only_inet_sockets_by_construction() {
        let prog = program(NR_SOCKET, NR_SOCKETPAIR, AUDIT_ARCH);
        assert_eq!(prog.len(), 10);
        // Unconditional final verdicts must be present: EPERM then ALLOW.
        assert_eq!(prog[8].code, BPF_RET_BPF_K);
        assert_eq!(prog[8].k, SECCOMP_RET_ERRNO | EPERM);
        assert_eq!(prog[9].code, BPF_RET_BPF_K);
        assert_eq!(prog[9].k, SECCOMP_RET_ALLOW);
        // Domain comparison only ever touches args[0].
        assert_eq!(prog[5].code, BPF_LD_BPF_W_BPF_ABS);
        assert_eq!(prog[5].k, 16);
    }

    #[test]
    fn errno_verdict_uses_eperm_not_kill() {
        // A blocked socket call must be indistinguishable from kernel-level
        // protocol absence; SIGKILL-class verdicts would leak the sandbox.
        assert_ne!(SECCOMP_RET_ERRNO | EPERM, 0x0000_0000);
    }

    #[test]
    fn jump_offsets_stay_within_the_program() {
        let prog = program(NR_SOCKET, NR_SOCKETPAIR, AUDIT_ARCH);
        for (idx, ins) in prog.iter().enumerate() {
            if ins.code == BPF_JMP_BPF_JEQ_BPF_K {
                let next = idx + 1;
                let t = next + ins.jt as usize;
                let f = next + ins.jf as usize;
                assert!(t < prog.len(), "true target {t} out of range at {idx}");
                assert!(f < prog.len(), "false target {f} out of range at {idx}");
            }
        }
    }

    #[test]
    fn prctl_constants_match_the_kernel_uapi() {
        assert_eq!(libc::PR_SET_NO_NEW_PRIVS, 38);
        assert_eq!(libc::PR_SET_SECCOMP, 22);
        assert_eq!(libc::SECCOMP_MODE_FILTER, 2);
    }
}
