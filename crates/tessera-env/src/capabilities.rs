//! Linux process capability inspection and permanent post-initialization drop.
//!
//! Privileged display processes (`tessera`, `tessera-shell`) may start with a
//! narrow file capability (`setcap cap_sys_nice+ep`) so Linux DRM Vulkan
//! drivers grant `VK_QUEUE_GLOBAL_PRIORITY_HIGH`/`REALTIME` and the compositor
//! frame thread can enter bounded realtime scheduling even outside systemd.
//!
//! Carrying capabilities past initialization is unnecessary attack surface and
//! risks leaking privilege into worker threads or child processes. Call
//! [`drop_all`] immediately after GPU device creation and frame-thread
//! elevation — before spawning worker threads, publishing sockets, or forking
//! children — so the running process operates with empty Effective, Permitted,
//! Inheritable, and Ambient capability sets for the rest of its lifetime.
//!
//! Executing a file-capability binary also clears the process's dumpable flag
//! (`fs.suid_dumpable=0`), which makes `/proc/<pid>/exe` unreadable to every
//! same-user process, the compositor included. That severs the shell's
//! executable-bound `tessera-shell` IPC scope (ADR-0128), leaving the Dock and
//! launcher without their catalog. Once the capabilities are gone the process
//! holds no more authority than its user, so [`drop_all`] restores the flag.

/// Linux `CAP_SYS_NICE` capability bit index (`<linux/capability.h>`).
pub const CAP_SYS_NICE: u32 = 23;

/// Raw effective, permitted, and inheritable capability bitmasks for the
/// calling thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CapabilitySets {
    pub effective: u64,
    pub permitted: u64,
    pub inheritable: u64,
}

impl CapabilitySets {
    /// Whether capability bit `cap` is active in the effective set.
    pub const fn has_effective(self, cap: u32) -> bool {
        cap < 64 && (self.effective & (1u64 << cap)) != 0
    }

    /// Whether capability bit `cap` is present in the permitted set.
    pub const fn has_permitted(self, cap: u32) -> bool {
        cap < 64 && (self.permitted & (1u64 << cap)) != 0
    }

    /// Whether every capability set is completely empty.
    pub const fn is_empty(self) -> bool {
        self.effective == 0 && self.permitted == 0 && self.inheritable == 0
    }
}

/// Outcome of [`drop_all`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropOutcome {
    /// The thread already held no capabilities in any set.
    AlreadyEmpty,
    /// Capabilities were permanently cleared; carries the sets held prior to
    /// dropping so the caller can emit one concise audit record.
    Dropped { previous: CapabilitySets },
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{CapabilitySets, DropOutcome};
    use std::io;

    /// Linux kernel capability v3 ABI (`<linux/capability.h>`).
    const LINUX_CAPABILITY_VERSION_3: u32 = 0x2008_0522;
    const LINUX_CAPABILITY_U32S_3: usize = 2;

    #[repr(C)]
    struct CapUserHeader {
        version: u32,
        pid: libc::c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CapUserData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    fn combine_u64(lo: u32, hi: u32) -> u64 {
        u64::from(lo) | (u64::from(hi) << 32)
    }

    pub(super) fn current() -> io::Result<CapabilitySets> {
        let mut header = CapUserHeader {
            version: LINUX_CAPABILITY_VERSION_3,
            pid: 0,
        };
        let mut data = [CapUserData::default(); LINUX_CAPABILITY_U32S_3];
        // SAFETY: `header` uses the v3 ABI with `pid = 0` (calling thread) and
        // `data` has the exact two-element layout required by v3 `capget(2)`.
        let rc = unsafe { libc::syscall(libc::SYS_capget, &mut header, data.as_mut_ptr()) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(CapabilitySets {
            effective: combine_u64(data[0].effective, data[1].effective),
            permitted: combine_u64(data[0].permitted, data[1].permitted),
            inheritable: combine_u64(data[0].inheritable, data[1].inheritable),
        })
    }

    fn clear_ambient() {
        // SAFETY: `PR_CAP_AMBIENT` with `PR_CAP_AMBIENT_CLEAR_ALL` takes zero
        // trailing arguments and only clears the calling thread's ambient set.
        // Older kernels or restricted seccomp profiles may return EINVAL/EPERM,
        // which is benign when ambient capabilities are unavailable.
        let _ = unsafe {
            libc::prctl(
                libc::PR_CAP_AMBIENT,
                libc::PR_CAP_AMBIENT_CLEAR_ALL,
                0,
                0,
                0,
            )
        };
    }

    pub(super) fn dumpable() -> io::Result<bool> {
        // SAFETY: `PR_GET_DUMPABLE` takes no arguments and only reads the
        // calling process's flag.
        let rc = unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(rc == 1)
    }

    /// Restore the dumpable flag an exec with file capabilities cleared. Only
    /// sound once every capability set is verified empty.
    fn restore_dumpable() -> io::Result<()> {
        // SAFETY: `PR_SET_DUMPABLE` with `1` (SUID_DUMP_USER) only sets the
        // calling process's flag.
        let rc = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn drop_all() -> io::Result<DropOutcome> {
        clear_ambient();
        let before = current()?;
        if before.is_empty() {
            restore_dumpable()?;
            return Ok(DropOutcome::AlreadyEmpty);
        }
        let header = CapUserHeader {
            version: LINUX_CAPABILITY_VERSION_3,
            pid: 0,
        };
        let zeroed = [CapUserData::default(); LINUX_CAPABILITY_U32S_3];
        // SAFETY: `header` uses the v3 ABI with `pid = 0` (calling thread) and
        // `zeroed` is a valid two-element all-zero capability payload.
        let rc = unsafe { libc::syscall(libc::SYS_capset, &header, zeroed.as_ptr()) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        let after = current()?;
        if !after.is_empty() {
            return Err(io::Error::other(format!(
                "capabilities persisted after capset: eff={:#018x} prm={:#018x} inh={:#018x}",
                after.effective, after.permitted, after.inheritable
            )));
        }
        restore_dumpable()?;
        Ok(DropOutcome::Dropped { previous: before })
    }
}

/// Read the calling thread's Linux capability sets via `capget(2)`.
pub fn current() -> std::io::Result<CapabilitySets> {
    #[cfg(target_os = "linux")]
    {
        linux::current()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(CapabilitySets::default())
    }
}

/// Permanently drop all Ambient, Effective, Permitted, and Inheritable
/// capabilities from the calling thread via `prctl(PR_CAP_AMBIENT_CLEAR_ALL)`
/// and `capset(2)`, verifying the sets are empty afterward, then mark the
/// process dumpable again so same-user peers can resolve `/proc/<pid>/exe`.
///
/// Must be called on the main thread **before** spawning worker threads or
/// child processes, because `capset(2)` acts on the calling thread only and
/// threads created earlier keep their inherited sets.
pub fn drop_all() -> std::io::Result<DropOutcome> {
    #[cfg(target_os = "linux")]
    {
        linux::drop_all()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(DropOutcome::AlreadyEmpty)
    }
}

/// Whether the process is dumpable (`prctl(PR_GET_DUMPABLE) == 1`).
pub fn dumpable() -> std::io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        linux::dumpable()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(true)
    }
}

/// Drop all capabilities and emit one concise audit log record when privileges
/// were present (or a warning if `Inheritable` was misconfigured, e.g. `+eip`
/// instead of `+ep`).
///
/// Fails closed: returns `Err` if capabilities were present and the kernel
/// refused to clear them, so callers refuse to continue running privileged.
/// Unprivileged processes (`AlreadyEmpty`) always return `Ok(())`.
pub fn drop_all_and_log(component: &str) -> std::io::Result<()> {
    match drop_all()? {
        DropOutcome::AlreadyEmpty => Ok(()),
        DropOutcome::Dropped { previous } => {
            if previous.inheritable != 0 {
                log::warn!(
                    "{component}: dropped unexpected inheritable capabilities (CapInh={:#018x}); \
                     use `setcap cap_sys_nice+ep` rather than `+eip` so child processes never inherit privilege",
                    previous.inheritable
                );
            }
            log::info!(
                "{component}: permanently dropped all process capabilities after initialization \
                 (was CapEff={:#018x}, CapPrm={:#018x})",
                previous.effective,
                previous.permitted
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_sets_check_bit_23_and_emptiness() {
        let empty = CapabilitySets::default();
        assert!(empty.is_empty());
        assert!(!empty.has_effective(CAP_SYS_NICE));
        assert!(!empty.has_permitted(CAP_SYS_NICE));

        let with_nice = CapabilitySets {
            effective: 1u64 << CAP_SYS_NICE,
            permitted: 1u64 << CAP_SYS_NICE,
            inheritable: 0,
        };
        assert!(!with_nice.is_empty());
        assert!(with_nice.has_effective(CAP_SYS_NICE));
        assert!(with_nice.has_permitted(CAP_SYS_NICE));
        assert!(!with_nice.has_effective(64));
    }

    #[test]
    fn capget_and_drop_all_leave_thread_without_capabilities() {
        let _before = current().expect("capget(2) must succeed on current thread");
        let outcome = drop_all().expect("drop_all() must succeed");
        assert!(matches!(
            outcome,
            DropOutcome::AlreadyEmpty | DropOutcome::Dropped { .. }
        ));
        let after = current().expect("capget(2) after drop_all");
        assert!(
            after.is_empty(),
            "all capability sets must be empty after drop_all(), got {after:?}"
        );
        assert!(dumpable().expect("PR_GET_DUMPABLE"));
        // Second call is an idempotent no-op.
        assert_eq!(
            drop_all().expect("idempotent drop_all"),
            DropOutcome::AlreadyEmpty
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn drop_all_lets_a_same_user_peer_resolve_the_exe_again() {
        // A `setcap cap_sys_nice+ep` exec leaves the process non-dumpable;
        // model that in a forked child (tests run without file caps) and check
        // the parent, a separate same-user process like the compositor, can
        // read the child's `/proc/<pid>/exe` only after `drop_all`.
        fn pipe() -> [libc::c_int; 2] {
            let mut fds = [0; 2];
            // SAFETY: `fds` is a valid two-element buffer for pipe(2).
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            fds
        }
        fn send(fd: libc::c_int) {
            // SAFETY: writes one byte from a valid stack buffer.
            assert_eq!(unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) }, 1);
        }
        fn recv(fd: libc::c_int) -> bool {
            let mut byte = 0u8;
            // SAFETY: reads one byte into a valid stack buffer.
            unsafe { libc::read(fd, (&raw mut byte).cast(), 1) == 1 }
        }
        let to_parent = pipe();
        let to_child = pipe();
        // SAFETY: the child only issues async-signal-safe syscalls (prctl,
        // capget/capset, read/write) before `_exit`.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            // SAFETY: async-signal-safe calls only; `_exit` never unwinds.
            unsafe {
                let mut ok = libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0;
                send(to_parent[1]);
                ok &= recv(to_child[0]) && drop_all().is_ok();
                send(to_parent[1]);
                recv(to_child[0]);
                libc::_exit(i32::from(!ok));
            }
        }
        let exe = format!("/proc/{pid}/exe");
        assert!(recv(to_parent[0]));
        let before = std::fs::read_link(&exe);
        send(to_child[1]);
        assert!(recv(to_parent[0]));
        let after = std::fs::read_link(&exe);
        send(to_child[1]);
        let mut status = 0;
        // SAFETY: reaps the child forked above.
        assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
        assert_eq!(
            before.map_err(|error| error.raw_os_error()).err(),
            Some(Some(libc::EACCES)),
            "a non-dumpable peer's exe must be unreadable"
        );
        assert!(
            after.is_ok(),
            "drop_all must make the exe resolvable: {after:?}"
        );
    }
}
