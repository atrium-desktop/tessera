//! Apply the startup plan to frame, feeder and background threads.
use super::plan::{FrameClass, SchedPlan, SchedPolicy, ThreadRole};
#[cfg(target_os = "linux")]
use super::topology::CPU_SETSIZE;
use std::sync::OnceLock;

/// The process-wide scheduling plan, armed once at compositor startup by
/// [`arm_global_plan`]. Threads spawned anywhere in the process call
/// [`mark_background`] / [`mark_frame_feeder`] without threading a plan
/// through every spawn site; they read this global.
static GLOBAL_PLAN: OnceLock<SchedPlan> = OnceLock::new();

/// Install the process-wide scheduling plan. Called exactly once at
/// compositor startup, before any worker thread is spawned. Threads created
/// later consult it via the role helpers.
pub fn arm_global_plan(plan: SchedPlan) {
    let _ = GLOBAL_PLAN.set(plan);
}

/// The installed global plan, falling back to a disabled default when
/// nothing was armed (unit tests, non-compositor entry points).
pub(super) fn global_plan() -> &'static SchedPlan {
    GLOBAL_PLAN.get_or_init(SchedPlan::inert)
}

/// Apply `plan` to the calling thread for `role`, logging each outcome.
///
/// Order: try the house realtime policy for the role first; if the kernel
/// refuses (no `CAP_SYS_NICE` / `RLIMIT_RTPRIO`), fall back through `SCHED_OTHER`
/// with a role-appropriate nice. Then apply the role's CPU pin.
///
/// The nice level is applied **whether or not** realtime was requested: a
/// session that cannot take a realtime slot still must not run at parity with
/// a compile, and that is the protection every session can have.
pub fn apply_role(plan: &SchedPlan, role: ThreadRole) {
    #[cfg(target_os = "linux")]
    {
        if plan.frame_class() == FrameClass::Realtime {
            apply_sched_policy(plan, role);
        } else {
            set_other_nice(role, plan.nice_for(role));
        }
        if let Some(pin) = plan.pin_for(role) {
            apply_pin(pin, role);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (plan, role);
    }
}

#[cfg(target_os = "linux")]
fn apply_sched_policy(plan: &SchedPlan, role: ThreadRole) {
    if plan.policy_for(role) == SchedPolicy::RoundRobin {
        let priority = plan.rt_priority_for(role);
        // Protect the inherited limit before promotion. Children must never
        // compete with the frame thread at its realtime priority.
        if super::realtime::install_handler()
            && try_set_sched(libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, priority)
        {
            log::info!("sched[{role}]: elevated to SCHED_RR priority {priority} (reset-on-fork)");
            return;
        }
    }
    let _ = try_set_sched(libc::SCHED_OTHER, 0);
    set_other_nice(role, plan.nice_for(role));
}

fn try_set_sched(policy: i32, priority: i32) -> bool {
    let param = libc::sched_param {
        sched_priority: priority,
    };
    let rc = unsafe { libc::sched_setscheduler(0, policy, &param) };
    if rc == 0 {
        true
    } else {
        let err = std::io::Error::last_os_error();
        log::debug!("sched: sched_setscheduler(policy={policy}) rejected: {err}");
        false
    }
}

fn set_other_nice(role: ThreadRole, nice: i32) {
    let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) };
    if rc == 0 {
        if nice < 0 {
            log::info!("sched[{role}]: elevated to nice {nice}");
        } else {
            log::debug!("sched[{role}]: adjusted nice {nice}");
        }
    } else {
        // The startup delegation report already named the missing grant and
        // its remediation (ADR-0280); repeating the advice per thread would
        // be noise, and "run under tessera.service" was wrong for the case
        // that mattered — the unit cannot exceed the user manager's limits.
        let err = std::io::Error::last_os_error();
        log::debug!("sched[{role}]: setpriority({nice}) rejected: {err}");
    }
}

fn apply_pin(pin: &[usize], role: ThreadRole) {
    #[cfg(target_os = "linux")]
    {
        let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        unsafe { libc::CPU_ZERO(&mut set) };
        for cpu in pin {
            if *cpu < CPU_SETSIZE {
                unsafe { libc::CPU_SET(*cpu, &mut set) };
            }
        }
        let size = std::mem::size_of::<libc::cpu_set_t>();
        let rc = unsafe { libc::sched_setaffinity(0, size, &set) };
        if rc == 0 {
            if role == ThreadRole::Frame {
                log::info!("sched[{role}]: pinned to dedicated CPU {:?}", pin);
            } else {
                log::debug!("sched[{role}]: pinned to CPUs {:?}", pin);
            }
        } else {
            let err = std::io::Error::last_os_error();
            log::warn!("sched[{role}]: sched_setaffinity rejected: {err}");
        }
    }
}

/// Mark the calling thread as `Background`, using the process-wide plan armed
/// at startup.
pub fn mark_background() {
    apply_role(global_plan(), ThreadRole::Background);
}

/// Demote the session child-spawner (and IPC accept) thread from `SCHED_RR` to
/// ordinary `SCHED_OTHER` at `nice 0`, pinned off the frame core.
///
/// Unlike [`mark_background`], this deliberately keeps `nice 0` rather than
/// `nice +10`: on Linux without `RLIMIT_NICE`, a `nice +10` thread cannot raise
/// its forked children (`tessera-shell`, `tessera-lock`, `tessera-idle`) back
/// to `nice 0`, which would trap the desktop shell below ordinary applications.
pub fn mark_session_spawner() {
    #[cfg(target_os = "linux")]
    {
        let plan = global_plan();
        let _ = try_set_sched(libc::SCHED_OTHER, 0);
        set_other_nice(ThreadRole::Background, 0);
        if let Some(pin) = plan.pin_for(ThreadRole::Background) {
            apply_pin(pin, ThreadRole::Background);
        }
    }
}

/// Mark the calling thread as a `FrameFeeder` (capture/wallpaper), using the
/// process-wide plan armed at startup.
pub fn mark_frame_feeder() {
    apply_role(global_plan(), ThreadRole::FrameFeeder);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn test_realtime_policy_sets_reset_on_fork_so_children_revert_to_other() {
        let handle = std::thread::spawn(|| {
            if !try_set_sched(libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, 1) {
                // Unprivileged CI environments without RLIMIT_RTPRIO cannot
                // acquire SCHED_RR; skip cleanly.
                return None;
            }
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg("awk '{print $41}' /proc/self/stat")
                .output()
                .expect("spawn child under SCHED_RESET_ON_FORK");
            let policy: i32 = String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse()
                .expect("parse child scheduling policy");
            Some(policy)
        });
        if let Some(child_policy) = handle.join().expect("rt reset-on-fork test thread") {
            assert_eq!(
                child_policy,
                libc::SCHED_OTHER,
                "child forked from SCHED_RR|SCHED_RESET_ON_FORK must revert to SCHED_OTHER"
            );
        }
    }
}
