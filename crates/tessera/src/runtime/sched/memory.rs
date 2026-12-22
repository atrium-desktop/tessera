//! Process memory residency at startup.
use super::plan::MemoryLock;

/// Lock the compositor's resident memory so background-IO pressure cannot push
/// the frame path out to disk.
///
/// Best-effort, and scoped by `SchedPlan::memory_lock`: `MCL_FUTURE` turns
/// every later allocation into an unreclaimable commitment, which is the wrong
/// trade during the memory pressure a compile creates. `MemoryLock::Current`
/// needs a bounded `RLIMIT_MEMLOCK` ceiling (`LimitMEMLOCK=512M`, ADR-0306);
/// `MemoryLock::All` requires `unlimited` (or `CAP_IPC_LOCK`).
/// [`super::delegation`] reports any shortfall once (ADR-0280, ADR-0306).
pub fn lockdown_memory(memory_lock: MemoryLock) {
    #[cfg(target_os = "linux")]
    {
        let flags = match memory_lock {
            MemoryLock::Off => return,
            MemoryLock::Current => libc::MCL_CURRENT,
            MemoryLock::All => libc::MCL_CURRENT | libc::MCL_FUTURE,
        };
        let rc = unsafe { libc::mlockall(flags) };
        if rc == 0 {
            log::info!("sched: compositor memory locked ({memory_lock:?})");
        } else {
            let err = std::io::Error::last_os_error();
            log::debug!("sched: mlockall({memory_lock:?}) rejected: {err}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = memory_lock;
    }
}
