//! Whether the kernel actually grants the frame-loop privileges this session
//! asks for (ADR-0280).
//!
//! `LimitRTPRIO`, `LimitNICE`, and `LimitMEMLOCK` on `tessera.service` only
//! *request* privileges. A process can never raise a resource limit above its
//! parent's hard limit, and the parent of every user unit is the systemd **user
//! manager** (`user@UID.service`), which logind starts with the PAM defaults:
//! `RLIMIT_RTPRIO=0`, `RLIMIT_NICE=0`, `RLIMIT_MEMLOCK=8 MiB`. Declaring the
//! grant only on the compositor's own unit therefore clamps all three to
//! nothing, and the elevation, negative-nice, and `mlockall` calls in
//! `super::core` fail with `EPERM`/`ENOMEM` on the next start.
//!
//! Field measurement is why this module exists: a shipped session ran with
//! `/proc/<pid>/limits` reporting `0 / 0 / 8388608` while the unit asked for
//! `50 / -15 / infinity`, and the only trace was a per-syscall warning telling
//! the operator to "run under tessera.service" — which it already was.
//!
//! The consequence is desktop-wide (multi-second frame stalls, input lag, a
//! frozen or black screen under load) and invisible in every other signal, so
//! the compositor verifies the **effective** limits once at startup and names
//! the exact remediation. Per-syscall failures stay at debug: they are the
//! consequence, not the diagnosis.

use super::core::{MemoryLock, SchedPlan, ThreadRole};

/// The drop-in that grants the privileges, relative to the workspace root.
const DROP_IN_SOURCE: &str =
    "system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf";

/// Where that drop-in installs, and the path the operator must create.
const DROP_IN_TARGET: &str =
    "/usr/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf";

/// `getrlimit`'s "no limit" value. `rlim_t` is `u64` on Linux and
/// `RLIM_INFINITY` is all-ones, asserted at compile time below so the two
/// spellings can never drift.
const UNLIMITED: u64 = u64::MAX;

#[cfg(target_os = "linux")]
const _: () = assert!(libc::RLIM_INFINITY == UNLIMITED);

/// Read one soft limit, or `UNLIMITED` when the kernel refuses to report it.
///
/// A macro rather than a function because the resource parameter's type differs
/// between libc targets (`__rlimit_resource_t` on glibc, `c_int` on musl) and
/// naming it would pin this module to one of them.
#[cfg(target_os = "linux")]
macro_rules! soft_limit {
    ($resource:expr) => {{
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a fully initialised `rlimit`; `getrlimit` either
        // fills it or fails without touching it.
        if unsafe { libc::getrlimit($resource, &mut limit) } == 0 {
            limit.rlim_cur as u64
        } else {
            UNLIMITED
        }
    }};
}

/// The four privileges that gate frame-loop CPU scheduling, memory lockdown,
/// and hardware GPU queue preemption (ADR-0280, ADR-0302).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Privilege {
    rtprio: u64,
    nice: u64,
    memlock: u64,
    /// Effective `CAP_SYS_NICE` (Linux capability bit 23), required by DRM
    /// Vulkan drivers to grant `VK_QUEUE_GLOBAL_PRIORITY_HIGH/REALTIME`.
    cap_sys_nice: bool,
}

/// Linux `CAP_SYS_NICE` capability bit index (`<linux/capability.h>`).
const CAP_SYS_NICE_BIT: u32 = 23;

/// Parse effective `CAP_SYS_NICE` from `/proc/self/status` contents.
/// Returns `None` if the line is missing or malformed.
fn parse_cap_sys_nice_from_proc_status(status: &str) -> Option<bool> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("CapEff:") {
            let mask = u64::from_str_radix(rest.trim(), 16).ok()?;
            return Some((mask & (1u64 << CAP_SYS_NICE_BIT)) != 0);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn effective_cap_sys_nice() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| parse_cap_sys_nice_from_proc_status(&s))
        // Treat unreadable procfs as granted so we never invent unactionable warnings.
        .unwrap_or(true)
}

impl Privilege {
    /// Read the *effective* (soft) limits and capabilities of the calling process.
    ///
    /// A failing `getrlimit` or unreadable `/proc/self/status` is treated as
    /// "granted" rather than "missing": this diagnostic must never invent a
    /// remediation the operator cannot act on, and the syscalls it predicts
    /// are still attempted and logged.
    #[cfg(target_os = "linux")]
    pub(crate) fn effective() -> Self {
        Self {
            rtprio: soft_limit!(libc::RLIMIT_RTPRIO),
            nice: soft_limit!(libc::RLIMIT_NICE),
            memlock: soft_limit!(libc::RLIMIT_MEMLOCK),
            cap_sys_nice: effective_cap_sys_nice(),
        }
    }

    /// Non-Linux targets have no resource limits to read.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn effective() -> Self {
        Self {
            rtprio: UNLIMITED,
            nice: UNLIMITED,
            memlock: UNLIMITED,
            cap_sys_nice: true,
        }
    }

    /// Whether `SCHED_FIFO`/`SCHED_RR` at `priority` is permitted.
    fn allows_rtprio(self, priority: i32) -> bool {
        self.rtprio == UNLIMITED || self.rtprio >= priority.max(0) as u64
    }

    /// Whether `nice` is permitted. `RLIMIT_NICE` stores the *offset* from 20,
    /// so raising a thread to `nice` needs a limit of at least `20 - nice`.
    fn allows_nice(self, nice: i32) -> bool {
        if nice >= 0 {
            return true;
        }
        self.nice == UNLIMITED || self.nice >= (20 - nice) as u64
    }

    /// Whether `mlockall(MCL_CURRENT | MCL_FUTURE)` is permitted.
    fn allows_mlockall(self) -> bool {
        self.memlock == UNLIMITED
    }
}

/// The one-line diagnosis for a privilege shortfall, or `None` when the plan
/// can be applied as configured.
///
/// Pure so the wording that operators depend on is unit-tested rather than
/// discovered in the field.
pub(crate) fn diagnosis(privilege: Privilege, plan: &SchedPlan) -> Option<String> {
    let mut missing_limits: Vec<String> = Vec::new();
    if plan.realtime_enabled() {
        let rt_priority = plan.rt_priority_for(ThreadRole::Frame);
        if !privilege.allows_rtprio(rt_priority) {
            missing_limits.push(format!(
                "RLIMIT_RTPRIO={} (needs {rt_priority})",
                privilege.rtprio
            ));
        }
    }
    // The frame thread's nice is applied in *every* class, so it is checked in
    // every class. A session that cannot lower its nice still runs; it just
    // says so, because that difference is "responsive while compiling" versus
    // "not".
    let frame_nice = plan.nice_for(ThreadRole::Frame);
    if !privilege.allows_nice(frame_nice) {
        missing_limits.push(format!(
            "RLIMIT_NICE={} (needs {})",
            privilege.nice,
            20 - frame_nice
        ));
    }
    if plan.memory_lock() != MemoryLock::Off && !privilege.allows_mlockall() {
        missing_limits.push(format!("RLIMIT_MEMLOCK={}", privilege.memlock));
    }
    let missing_gpu_cap = plan.realtime_enabled() && !privilege.cap_sys_nice;

    if missing_limits.is_empty() && !missing_gpu_cap {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !missing_limits.is_empty() {
        parts.push(format!(
            "the kernel denies the frame-loop limits this session asks for ({}); \
             the frame loop keeps its inherited priority and can stall the whole desktop under \
             CPU or swap pressure. A per-unit limit cannot exceed the user manager's hard limits, \
             so install {DROP_IN_SOURCE} as {DROP_IN_TARGET} \
             (LimitRTPRIO=50, LimitNICE=-15, LimitMEMLOCK=infinity), run \
             `systemctl daemon-reload`, and open a new session.",
            missing_limits.join(", "),
        ));
    }
    if missing_gpu_cap {
        parts.push(
            "effective CAP_SYS_NICE is absent; Vulkan DRM drivers require CAP_SYS_NICE to grant \
             VK_QUEUE_GLOBAL_PRIORITY_HIGH/REALTIME for GPU preemption under 3D load. Grant it \
             with `sudo setcap cap_sys_nice+ep /usr/bin/tessera` (and optionally `/usr/bin/tessera-shell` \
             for shell-side GPU preemption)."
                .to_string(),
        );
    }
    Some(format!("sched: {}", parts.join(" Also, ")))
}

/// Verify the delegation once, at startup, and report a shortfall exactly once.
///
/// Called before any worker thread exists, so the message is not interleaved
/// with frame-loop traffic and the operator sees it at the top of the session.
pub(crate) fn report(plan: &SchedPlan) {
    if let Some(message) = diagnosis(Privilege::effective(), plan) {
        log::warn!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::sched::core::MemoryLock;

    const GRANTED: Privilege = Privilege {
        rtprio: UNLIMITED,
        nice: UNLIMITED,
        memlock: UNLIMITED,
        cap_sys_nice: true,
    };

    /// The PAM defaults every `user@UID.service` starts with.
    const PAM_DEFAULTS: Privilege = Privilege {
        rtprio: 0,
        nice: 0,
        memlock: 8 * 1024 * 1024,
        cap_sys_nice: false,
    };

    /// A bare-metal session: realtime, no pin, nice -10, resident memory
    /// locked.
    fn full_plan() -> SchedPlan {
        SchedPlan::detect(true, false, 10, -10, MemoryLock::Current)
    }

    /// What a nested development session resolves to: no realtime, no pin,
    /// but the nice level and the memory lock kept.
    fn nested_plan() -> SchedPlan {
        full_plan().without_privileged_elevation()
    }

    #[test]
    fn an_unlimited_delegation_needs_no_diagnosis() {
        assert_eq!(diagnosis(GRANTED, &full_plan()), None);
    }

    #[test]
    fn the_pam_defaults_report_all_three_limits_with_the_remediation() {
        let message =
            diagnosis(PAM_DEFAULTS, &full_plan()).expect("default PAM limits leave the plan unmet");
        assert!(message.contains("RLIMIT_RTPRIO=0 (needs 10)"), "{message}");
        assert!(message.contains("RLIMIT_NICE=0 (needs 30)"), "{message}");
        assert!(message.contains("RLIMIT_MEMLOCK=8388608"), "{message}");
        // The remediation must name the file to install and the reload that
        // makes it take effect; a message without either is not actionable.
        assert!(
            message.contains("50-tessera-compositor-limits.conf"),
            "{message}"
        );
        assert!(message.contains("systemctl daemon-reload"), "{message}");
    }

    #[test]
    fn a_nested_session_only_reports_what_it_actually_asks_for() {
        // The nested plan wants no realtime slot, so the PAM `RTPRIO=0` is not
        // a shortfall and must not be reported: telling a development session
        // to install a system-level drop-in for a privilege it never requested
        // is exactly the noise that makes operators stop reading the warning.
        let message = diagnosis(PAM_DEFAULTS, &nested_plan())
            .expect("the nested plan still cannot lower its nice");
        assert!(!message.contains("RLIMIT_RTPRIO"), "{message}");
        assert!(message.contains("RLIMIT_NICE=0 (needs 30)"), "{message}");
        assert!(message.contains("RLIMIT_MEMLOCK=8388608"), "{message}");
    }

    #[test]
    fn a_nested_session_with_no_privileged_requests_is_silent() {
        // Nothing privileged asked for: no warning at all.
        let plan =
            SchedPlan::detect(true, false, 10, 0, MemoryLock::Off).without_privileged_elevation();
        assert_eq!(diagnosis(PAM_DEFAULTS, &plan), None);
    }

    #[test]
    fn a_granted_rt_limit_covers_the_configured_priority() {
        let privilege = Privilege {
            rtprio: 50,
            ..GRANTED
        };
        assert_eq!(diagnosis(privilege, &full_plan()), None);
        // One below the configured priority is still a shortfall.
        let tight = Privilege {
            rtprio: 9,
            ..GRANTED
        };
        assert!(diagnosis(tight, &full_plan()).is_some());
    }

    #[test]
    fn a_negative_nice_needs_the_offset_encoded_limit() {
        let privilege = Privilege {
            nice: 29,
            ..GRANTED
        };
        assert!(
            diagnosis(privilege, &full_plan()).is_some(),
            "nice -10 needs RLIMIT_NICE >= 30, not 29"
        );
        let privilege = Privilege {
            nice: 30,
            ..GRANTED
        };
        assert_eq!(diagnosis(privilege, &full_plan()), None);
    }

    #[test]
    fn a_zero_frame_nice_never_needs_a_privilege() {
        // The default `RLIMIT_NICE` of 0 still permits keeping nice 0.
        assert!(PAM_DEFAULTS.allows_nice(0));
        assert!(!PAM_DEFAULTS.allows_nice(-1));
    }

    #[test]
    fn a_bounded_memlock_limit_is_always_a_shortfall() {
        let privilege = Privilege {
            memlock: 1024 * 1024 * 1024,
            ..GRANTED
        };
        assert!(
            diagnosis(privilege, &full_plan()).is_some(),
            "mlockall locks the resident set, so only an unlimited grant satisfies it"
        );
    }

    #[test]
    fn an_off_memory_lock_never_needs_memlock() {
        let plan = SchedPlan::detect(true, false, 10, -10, MemoryLock::Off);
        let privilege = Privilege {
            memlock: 0,
            ..GRANTED
        };
        assert_eq!(diagnosis(privilege, &plan), None);
    }

    #[test]
    fn missing_cap_sys_nice_is_reported_for_realtime_sessions_only() {
        let no_cap = Privilege {
            cap_sys_nice: false,
            ..GRANTED
        };
        let message =
            diagnosis(no_cap, &full_plan()).expect("missing CAP_SYS_NICE must be diagnosed");
        assert!(message.contains("CAP_SYS_NICE"), "{message}");
        assert!(message.contains("setcap cap_sys_nice+ep"), "{message}");
        // A nested session does not request realtime/GPU preemption and stays silent.
        assert_eq!(diagnosis(no_cap, &nested_plan()), None);
    }

    #[test]
    fn proc_status_cap_eff_parser_detects_cap_sys_nice_bit_23() {
        let with_cap = "Name:\ttessera\nCapEff:\t0000000000800000\n";
        let without_cap = "Name:\ttessera\nCapEff:\t0000000000000000\n";
        let missing = "Name:\ttessera\n";
        assert_eq!(parse_cap_sys_nice_from_proc_status(with_cap), Some(true));
        assert_eq!(
            parse_cap_sys_nice_from_proc_status(without_cap),
            Some(false)
        );
        assert_eq!(parse_cap_sys_nice_from_proc_status(missing), None);
    }
}
