//! Bound continuous realtime CPU use independently of frame deadlines.
use std::sync::atomic::{AtomicI32, Ordering};

// ADR-0302 [INV-ARCH-104]. Both limits are in microseconds.
const RTTIME_SOFT_US: libc::rlim_t = 500_000;
const RTTIME_HARD_US: libc::rlim_t = 1_000_000;

fn bounded_rttime_limit(current: libc::rlimit) -> libc::rlimit {
    let hard = current.rlim_max.min(RTTIME_HARD_US);
    libc::rlimit {
        rlim_cur: current.rlim_cur.min(RTTIME_SOFT_US).min(hard),
        rlim_max: hard,
    }
}

/// Clearing RESET_ON_FORK requires CAP_SYS_NICE even when lowering priority.
/// Keep the flag after capability drop. Called from signal context.
fn demote(tid: libc::pid_t) -> bool {
    let param = libc::sched_param { sched_priority: 0 };
    let policy = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;
    // SAFETY: the kernel only reads the initialized parameter during this call.
    unsafe { libc::sched_setscheduler(tid, policy, &param) == 0 }
}

// Zero means no pending signal. Keep failures until the loop reports them.
static OUTCOME: AtomicI32 = AtomicI32::new(0);
const DEMOTED: i32 = -1;

extern "C" fn handle_sigxcpu(_: libc::c_int) {
    // SIGXCPU can reach a worker. The compositor frame loop runs on the
    // thread group leader (TID == PID). Never log or allocate in this handler.
    // SAFETY: errno is local to this thread and restored before returning.
    unsafe {
        let errno = libc::__errno_location();
        let saved = *errno;
        if demote(libc::getpid()) {
            let _ = OUTCOME.compare_exchange(0, DEMOTED, Ordering::Relaxed, Ordering::Relaxed);
        } else {
            OUTCOME.store(*errno, Ordering::Relaxed);
        }
        *errno = saved;
    }
}

pub(super) fn report_demotion() {
    match OUTCOME.swap(0, Ordering::Relaxed) {
        0 => (),
        DEMOTED => log::warn!("sched[frame]: SIGXCPU demoted frame thread to SCHED_OTHER"),
        errno => log::error!(
            "sched[frame]: SIGXCPU failed to demote frame thread: {}",
            std::io::Error::from_raw_os_error(errno)
        ),
    }
}

pub(super) fn install_handler() -> bool {
    // SAFETY: the handler targets the main thread even on process-directed delivery.
    if unsafe { libc::gettid() != libc::getpid() } {
        log::error!("sched[frame]: realtime requires the process main thread");
        return false;
    }
    // SAFETY: all fields start zeroed and the handler has C ABI.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_sigxcpu as *const () as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGXCPU, &action, std::ptr::null_mut()) != 0 {
            log::error!(
                "sched[frame]: cannot install SIGXCPU handler: {}",
                std::io::Error::last_os_error()
            );
            return false;
        }
    }
    true
}

fn install_limits() -> std::io::Result<()> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: current is writable for the entire call.
    if unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut current) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let next = bounded_rttime_limit(current);
    // SAFETY: next contains a valid soft/hard pair and lives through the call.
    if unsafe { libc::setrlimit(libc::RLIMIT_RTTIME, &next) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    log::info!(
        "sched[frame]: installed RLIMIT_RTTIME watchdog (soft={}us, hard={}us, inherited_soft={}us, inherited_hard={}us)",
        next.rlim_cur,
        next.rlim_max,
        current.rlim_cur,
        current.rlim_max
    );
    Ok(())
}

/// Check the effective policy at loop entry, including inherited realtime.
pub(super) fn arm_if_realtime() {
    // SAFETY: zero selects the calling thread.
    let policy = unsafe { libc::sched_getscheduler(0) };
    if policy < 0 {
        log::error!(
            "sched[frame]: sched_getscheduler failed: {}",
            std::io::Error::last_os_error()
        );
    } else if !matches!(
        policy & !libc::SCHED_RESET_ON_FORK,
        libc::SCHED_RR | libc::SCHED_FIFO
    ) {
        return;
    } else if install_handler() {
        match install_limits() {
            Ok(()) => return,
            Err(err) => log::error!("sched[frame]: cannot arm RLIMIT_RTTIME: {err}"),
        }
    }
    if demote(0) {
        log::warn!("sched[frame]: reverted to SCHED_OTHER after watchdog setup failure");
    } else {
        log::error!(
            "sched[frame]: failed to leave unprotected realtime scheduling: {}",
            std::io::Error::last_os_error()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demotion_preserves_reset_on_fork_after_privilege_drop() {
        std::thread::spawn(|| {
            // A fair policy with RESET_ON_FORK exercises the same permission
            // check on CI hosts without realtime delegation.
            let param = libc::sched_param { sched_priority: 0 };
            let expected = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;
            // SAFETY: only this temporary thread changes policy.
            unsafe {
                assert_eq!(libc::sched_setscheduler(0, expected, &param), 0);
                assert!(demote(0), "{}", std::io::Error::last_os_error());
                assert_eq!(libc::sched_getscheduler(0), expected);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn rttime_watchdog_leaves_non_realtime_threads_untouched() {
        let handle = std::thread::spawn(|| {
            let mut before = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `before` is a valid initialized `rlimit`.
            assert_eq!(
                unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut before) },
                0
            );
            arm_if_realtime();
            let mut after = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `after` is a valid initialized `rlimit`.
            assert_eq!(
                unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut after) },
                0
            );
            (
                before.rlim_cur,
                before.rlim_max,
                after.rlim_cur,
                after.rlim_max,
            )
        });
        let (b_cur, b_max, a_cur, a_max) = handle.join().expect("watchdog test thread");
        assert_eq!((a_cur, a_max), (b_cur, b_max));
    }

    #[test]
    fn bounded_rttime_limit_caps_infinity_and_respects_stricter_hard_limit() {
        let unlimited = libc::rlimit {
            rlim_cur: libc::RLIM_INFINITY,
            rlim_max: libc::RLIM_INFINITY,
        };
        let capped = bounded_rttime_limit(unlimited);
        assert_eq!(capped.rlim_cur, RTTIME_SOFT_US);
        assert_eq!(capped.rlim_max, RTTIME_HARD_US);

        let strict = libc::rlimit {
            rlim_cur: 100_000,
            rlim_max: 200_000,
        };
        let clamped = bounded_rttime_limit(strict);
        assert_eq!(clamped.rlim_cur, 100_000);
        assert_eq!(clamped.rlim_max, 200_000);
    }
}
