//! Whether the kernel actually grants the frame-loop privileges this session
//! asks for (ADR-0280).
//!
//! `LimitRTPRIO`, `LimitNICE`, `LimitMEMLOCK`, and `LimitRTTIME` on
//! `tessera.service` only *request* privileges. A process can never raise a resource limit above its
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

/// Minimum `RLIMIT_MEMLOCK` ceiling required for startup `mlockall(MCL_CURRENT)`
/// (512 MiB, ~4-5x the compositor's observed ~110 MiB startup locked set,
/// matching `LimitMEMLOCK=512M` in `50-tessera-compositor-limits.conf`, ADR-0306).
const MIN_MEMLOCK_CURRENT_BYTES: u64 = 512 * 1024 * 1024;

/// Minimum `RLIMIT_RTTIME` ceiling (microseconds) so the frame loop's own
/// 500 ms soft watchdog budget is not prematurely cut short by a tighter parent
/// limit (ADR-0302, ADR-0306).
const MIN_RTTIME_US: u64 = 500_000;

/// Default Linux cgroup v2 `cpu.weight` when no slice drop-in raises it.
const DEFAULT_CGROUP_CPU_WEIGHT: u64 = 100;

/// The `session.slice` drop-in that pairs `CPUWeight=1000` and `MemoryLow=256M`.
const SESSION_SLICE_DROP_IN: &str =
    "system/lib/systemd/user/session.slice.d/50-tessera-compositor.conf";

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

/// The privileges that gate frame-loop CPU scheduling, memory lockdown,
/// cgroup v2 memory-reclaim protection, and hardware GPU queue preemption
/// (ADR-0280, ADR-0302, ADR-0305).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Privilege {
    rtprio: u64,
    nice: u64,
    memlock: u64,
    rttime: u64,
    /// Effective `CAP_SYS_NICE` (Linux capability bit 23), required by DRM
    /// Vulkan drivers to grant `VK_QUEUE_GLOBAL_PRIORITY_HIGH/REALTIME`.
    cap_sys_nice: bool,
    /// Ordered `(cgroup_name, memory_low_bytes)` chain from the top-level
    /// slice (e.g. `user.slice`) down to this process's own cgroup. Empty
    /// outside cgroup v2 or when cgroupfs is unreadable.
    memory_low_chain: Vec<(String, u64)>,
    /// Immediate `(parent_name, parent_cpu_weight, leaf_cpu_weight)` in cgroup
    /// v2. `None` outside cgroup v2 or when `cpu.weight` is unreadable.
    cpu_weight_pair: Option<(String, u64, u64)>,
}

/// Extract the unified cgroup v2 path (`0::<path>`) from `/proc/self/cgroup`.
fn parse_cgroup_v2_path(proc_cgroup: &str) -> Option<&str> {
    for line in proc_cgroup.lines() {
        if let Some(path) = line.strip_prefix("0::") {
            let path = path.trim();
            if path.starts_with('/') && path != "/" {
                return Some(path);
            }
        }
    }
    None
}

/// Parse one cgroup v2 `memory.low` file (`"max"` or a byte count).
fn parse_memory_low_bytes(content: &str) -> Option<u64> {
    let trimmed = content.trim();
    if trimmed == "max" {
        return Some(u64::MAX);
    }
    trimmed.parse::<u64>().ok()
}

#[cfg(target_os = "linux")]
fn read_memory_low_chain(cgroup_root: &std::path::Path, cgroup_path: &str) -> Vec<(String, u64)> {
    let mut chain = Vec::new();
    let mut cursor = cgroup_root.to_path_buf();
    for segment in cgroup_path.split('/').filter(|s| !s.is_empty()) {
        cursor.push(segment);
        let Ok(raw) = std::fs::read_to_string(cursor.join("memory.low")) else {
            return Vec::new();
        };
        let Some(bytes) = parse_memory_low_bytes(&raw) else {
            return Vec::new();
        };
        chain.push((segment.to_owned(), bytes));
    }
    chain
}

#[cfg(target_os = "linux")]
fn effective_memory_low_chain() -> Vec<(String, u64)> {
    let Ok(proc_cgroup) = std::fs::read_to_string("/proc/self/cgroup") else {
        return Vec::new();
    };
    let Some(path) = parse_cgroup_v2_path(&proc_cgroup) else {
        return Vec::new();
    };
    read_memory_low_chain(std::path::Path::new("/sys/fs/cgroup"), path)
}

#[cfg(target_os = "linux")]
fn read_cpu_weight_pair(
    cgroup_root: &std::path::Path,
    cgroup_path: &str,
) -> Option<(String, u64, u64)> {
    let segments: Vec<&str> = cgroup_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }
    let parent_name = segments[segments.len() - 2];
    let mut parent_dir = cgroup_root.to_path_buf();
    for seg in &segments[..segments.len() - 1] {
        parent_dir.push(seg);
    }
    let leaf_dir = parent_dir.join(segments[segments.len() - 1]);
    let parent_weight = std::fs::read_to_string(parent_dir.join("cpu.weight"))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    let leaf_weight = std::fs::read_to_string(leaf_dir.join("cpu.weight"))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    Some((parent_name.to_owned(), parent_weight, leaf_weight))
}

#[cfg(target_os = "linux")]
fn effective_cpu_weight_pair() -> Option<(String, u64, u64)> {
    let proc_cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = parse_cgroup_v2_path(&proc_cgroup)?;
    read_cpu_weight_pair(std::path::Path::new("/sys/fs/cgroup"), path)
}

/// If this unit itself requested elevated `cpu.weight` (e.g. `CPUWeight=1000`
/// on `tessera.service`) while its parent slice (`session.slice`) stays lower,
/// sibling `app.slice` workloads still receive an equal 1:1 CPU share because
/// cgroup v2 evaluates `cpu.weight` only among siblings of the same parent
/// (ADR-0306).
fn clamped_cpu_weight_parent(pair: Option<&(String, u64, u64)>) -> Option<(u64, String, u64)> {
    let (parent_name, parent_weight, leaf_weight) = pair?;
    if *leaf_weight <= DEFAULT_CGROUP_CPU_WEIGHT {
        return None;
    }
    if parent_name.ends_with(".slice") && *parent_weight < *leaf_weight {
        Some((*leaf_weight, parent_name.clone(), *parent_weight))
    } else {
        None
    }
}

/// If this unit itself requested `memory.low > 0` (e.g. `tessera.service`
/// declaring `MemoryLow=256M`), report any ancestor whose `memory.low` is lower
/// and therefore clamps the effective kernel protection floor (ADR-0305).
fn clamped_memory_low_ancestors(chain: &[(String, u64)]) -> Option<(u64, Vec<String>)> {
    let ((_, leaf_low), ancestors) = chain.split_last()?;
    if *leaf_low == 0 {
        return None;
    }
    let clamped: Vec<String> = ancestors
        .iter()
        .filter(|(_, low)| *low < *leaf_low)
        .map(|(name, low)| format!("{name}={low}"))
        .collect();
    if clamped.is_empty() {
        None
    } else {
        Some((*leaf_low, clamped))
    }
}

#[cfg(target_os = "linux")]
fn effective_cap_sys_nice() -> bool {
    tessera_env::capabilities::current()
        .map(|caps| caps.has_effective(tessera_env::capabilities::CAP_SYS_NICE))
        // Treat failed capget(2) as granted so we never invent unactionable warnings.
        .unwrap_or(true)
}

impl Privilege {
    /// Read the *effective* (soft) limits, capabilities, and cgroup v2 memory
    /// protection chain of the calling process.
    ///
    /// A failing `getrlimit`, `capget`, or unreadable cgroupfs is treated as
    /// "granted" rather than "missing": this diagnostic must never invent a
    /// remediation the operator cannot act on, and the syscalls it predicts
    /// are still attempted and logged.
    #[cfg(target_os = "linux")]
    pub(crate) fn effective() -> Self {
        Self {
            rtprio: soft_limit!(libc::RLIMIT_RTPRIO),
            nice: soft_limit!(libc::RLIMIT_NICE),
            memlock: soft_limit!(libc::RLIMIT_MEMLOCK),
            rttime: soft_limit!(libc::RLIMIT_RTTIME),
            cap_sys_nice: effective_cap_sys_nice(),
            memory_low_chain: effective_memory_low_chain(),
            cpu_weight_pair: effective_cpu_weight_pair(),
        }
    }

    /// Non-Linux targets have no resource limits to read.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn effective() -> Self {
        Self {
            rtprio: UNLIMITED,
            nice: UNLIMITED,
            memlock: UNLIMITED,
            rttime: 2_000_000,
            cap_sys_nice: true,
            memory_low_chain: Vec::new(),
            cpu_weight_pair: None,
        }
    }

    /// Whether `SCHED_RR` at `priority` is permitted.
    fn allows_rtprio(&self, priority: i32) -> bool {
        self.rtprio == UNLIMITED || self.rtprio >= priority.max(0) as u64
    }

    /// Whether `nice` is permitted. `RLIMIT_NICE` stores the *offset* from 20,
    /// so raising a thread to `nice` needs a limit of at least `20 - nice`.
    fn allows_nice(&self, nice: i32) -> bool {
        if nice >= 0 {
            return true;
        }
        self.nice == UNLIMITED || self.nice >= (20 - nice) as u64
    }

    /// Whether the requested `mlockall` mode is permitted.
    ///
    /// `MemoryLock::Current` locks only the startup resident working set
    /// (~110 MiB observed), so a bounded 512 MiB `RLIMIT_MEMLOCK` ceiling
    /// satisfies it without exposing unlimited memory locking across the entire
    /// user session (ADR-0306). `MemoryLock::All` (`MCL_FUTURE`) locks every
    /// future allocation and still requires an unlimited ceiling.
    fn allows_mlockall(&self, memory_lock: MemoryLock) -> bool {
        match memory_lock {
            MemoryLock::Off => true,
            MemoryLock::Current => {
                self.memlock == UNLIMITED || self.memlock >= MIN_MEMLOCK_CURRENT_BYTES
            }
            MemoryLock::All => self.memlock == UNLIMITED,
        }
    }
}

/// The one-line diagnosis for a privilege shortfall, or `None` when the plan
/// can be applied as configured.
///
/// Pure so the wording that operators depend on is unit-tested rather than
/// discovered in the field.
pub(crate) fn diagnosis(privilege: &Privilege, plan: &SchedPlan) -> Option<String> {
    let mut missing_limits: Vec<String> = Vec::new();
    if plan.realtime_enabled() {
        let rt_priority = plan.rt_priority_for(ThreadRole::Frame);
        if !privilege.allows_rtprio(rt_priority) {
            missing_limits.push(format!(
                "RLIMIT_RTPRIO={} (needs {rt_priority})",
                privilege.rtprio
            ));
        } else if privilege.rttime == UNLIMITED && privilege.rtprio > 0 {
            // Realtime scheduling is granted to the user session without a
            // session-wide `RLIMIT_RTTIME` safety net (e.g. outdated
            // `50-tessera-compositor-limits.conf` missing `LimitRTTIME=2000000`).
            missing_limits
                .push("RLIMIT_RTTIME=unlimited (recommend LimitRTTIME=2000000)".to_string());
        } else if privilege.rttime < MIN_RTTIME_US {
            missing_limits.push(format!(
                "RLIMIT_RTTIME={} (below {MIN_RTTIME_US}us frame watchdog budget)",
                privilege.rttime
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
    let memory_lock = plan.memory_lock();
    if !privilege.allows_mlockall(memory_lock) {
        match memory_lock {
            MemoryLock::Current => missing_limits.push(format!(
                "RLIMIT_MEMLOCK={} (needs {MIN_MEMLOCK_CURRENT_BYTES})",
                privilege.memlock
            )),
            MemoryLock::All => missing_limits.push(format!(
                "RLIMIT_MEMLOCK={} (needs unlimited for memory_lock=\"all\")",
                privilege.memlock
            )),
            MemoryLock::Off => {}
        }
    }
    let missing_gpu_cap = plan.realtime_enabled() && !privilege.cap_sys_nice;
    let clamped_memory_low = clamped_memory_low_ancestors(&privilege.memory_low_chain);
    let clamped_cpu_weight = clamped_cpu_weight_parent(privilege.cpu_weight_pair.as_ref());

    if missing_limits.is_empty()
        && !missing_gpu_cap
        && clamped_memory_low.is_none()
        && clamped_cpu_weight.is_none()
    {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !missing_limits.is_empty() {
        parts.push(format!(
            "the kernel denies the frame-loop limits this session asks for ({}); \
             the frame loop keeps its inherited priority and can stall the whole desktop under \
             CPU or swap pressure. A per-unit limit cannot exceed the user manager's hard limits, \
             so install {DROP_IN_SOURCE} as {DROP_IN_TARGET} \
             (LimitRTPRIO=50, LimitNICE=-15, LimitMEMLOCK=512M, LimitRTTIME=2000000), run \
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
    if let Some((requested, ancestors)) = clamped_memory_low {
        parts.push(format!(
            "cgroup v2 memory.low={requested} requested by this unit is clamped by ancestor(s) \
             ({}); install the 50-tessera-compositor-memory.conf drop-ins under user.slice.d and \
             user-.slice.d, {SESSION_SLICE_DROP_IN}, and {DROP_IN_TARGET} (MemoryLow=256M), \
             run `systemctl daemon-reload && systemctl --user daemon-reload`, and start a new session.",
            ancestors.join(", "),
        ));
    }
    if let Some((requested, parent_slice, parent_weight)) = clamped_cpu_weight {
        parts.push(format!(
            "cgroup v2 cpu.weight={requested} on this unit is diluted against sibling app.slice \
             because parent {parent_slice} has cpu.weight={parent_weight}; install \
             {SESSION_SLICE_DROP_IN} (CPUWeight={requested}) and run `systemctl --user daemon-reload`.",
        ));
    }
    Some(format!("sched: {}", parts.join(" Also, ")))
}

/// Verify the delegation once, at startup, and report a shortfall exactly once.
///
/// Called before any worker thread exists, so the message is not interleaved
/// with frame-loop traffic and the operator sees it at the top of the session.
pub(crate) fn report(plan: &SchedPlan) {
    if let Some(message) = diagnosis(&Privilege::effective(), plan) {
        log::warn!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::sched::core::MemoryLock;

    fn granted() -> Privilege {
        Privilege {
            rtprio: UNLIMITED,
            nice: UNLIMITED,
            memlock: UNLIMITED,
            rttime: 2_000_000,
            cap_sys_nice: true,
            memory_low_chain: Vec::new(),
            cpu_weight_pair: None,
        }
    }

    /// The PAM defaults every `user@UID.service` starts with.
    fn pam_defaults() -> Privilege {
        Privilege {
            rtprio: 0,
            nice: 0,
            memlock: 8 * 1024 * 1024,
            rttime: UNLIMITED,
            cap_sys_nice: false,
            memory_low_chain: Vec::new(),
            cpu_weight_pair: None,
        }
    }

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
        assert_eq!(diagnosis(&granted(), &full_plan()), None);
    }

    #[test]
    fn the_pam_defaults_report_all_three_limits_with_the_remediation() {
        let message = diagnosis(&pam_defaults(), &full_plan())
            .expect("default PAM limits leave the plan unmet");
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
        let message = diagnosis(&pam_defaults(), &nested_plan())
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
        assert_eq!(diagnosis(&pam_defaults(), &plan), None);
    }

    #[test]
    fn a_granted_rt_limit_covers_the_configured_priority() {
        let privilege = Privilege {
            rtprio: 50,
            ..granted()
        };
        assert_eq!(diagnosis(&privilege, &full_plan()), None);
        // One below the configured priority is still a shortfall.
        let tight = Privilege {
            rtprio: 9,
            ..granted()
        };
        assert!(diagnosis(&tight, &full_plan()).is_some());
    }

    #[test]
    fn a_negative_nice_needs_the_offset_encoded_limit() {
        let privilege = Privilege {
            nice: 29,
            ..granted()
        };
        assert!(
            diagnosis(&privilege, &full_plan()).is_some(),
            "nice -10 needs RLIMIT_NICE >= 30, not 29"
        );
        let privilege = Privilege {
            nice: 30,
            ..granted()
        };
        assert_eq!(diagnosis(&privilege, &full_plan()), None);
    }

    #[test]
    fn a_zero_frame_nice_never_needs_a_privilege() {
        // The default `RLIMIT_NICE` of 0 still permits keeping nice 0.
        assert!(pam_defaults().allows_nice(0));
        assert!(!pam_defaults().allows_nice(-1));
    }

    #[test]
    fn a_bounded_512m_memlock_satisfies_current_but_not_all() {
        let bounded = Privilege {
            memlock: MIN_MEMLOCK_CURRENT_BYTES,
            ..granted()
        };
        assert_eq!(
            diagnosis(&bounded, &full_plan()),
            None,
            "512 MiB RLIMIT_MEMLOCK satisfies startup mlockall(MCL_CURRENT)"
        );

        let too_small = Privilege {
            memlock: MIN_MEMLOCK_CURRENT_BYTES - 1,
            ..granted()
        };
        let message = diagnosis(&too_small, &full_plan())
            .expect("memlock below 512 MiB must be reported as a shortfall");
        assert!(message.contains("LimitMEMLOCK=512M"), "{message}");

        let all_plan = SchedPlan::detect(true, false, 10, -10, MemoryLock::All);
        let all_message = diagnosis(&bounded, &all_plan)
            .expect("memory_lock=\"all\" still requires unlimited RLIMIT_MEMLOCK");
        assert!(all_message.contains("unlimited"), "{all_message}");
    }

    #[test]
    fn an_off_memory_lock_never_needs_memlock() {
        let plan = SchedPlan::detect(true, false, 10, -10, MemoryLock::Off);
        let privilege = Privilege {
            memlock: 0,
            ..granted()
        };
        assert_eq!(diagnosis(&privilege, &plan), None);
    }

    #[test]
    fn missing_cap_sys_nice_is_reported_for_realtime_sessions_only() {
        let no_cap = Privilege {
            cap_sys_nice: false,
            ..granted()
        };
        let message =
            diagnosis(&no_cap, &full_plan()).expect("missing CAP_SYS_NICE must be diagnosed");
        assert!(message.contains("CAP_SYS_NICE"), "{message}");
        assert!(message.contains("setcap cap_sys_nice+ep"), "{message}");
        // A nested session does not request realtime/GPU preemption and stays silent.
        assert_eq!(diagnosis(&no_cap, &nested_plan()), None);
    }

    #[test]
    fn capability_query_uses_cap_sys_nice_bit_23() {
        let with_cap = tessera_env::capabilities::CapabilitySets {
            effective: 1u64 << tessera_env::capabilities::CAP_SYS_NICE,
            permitted: 1u64 << tessera_env::capabilities::CAP_SYS_NICE,
            inheritable: 0,
        };
        let without_cap = tessera_env::capabilities::CapabilitySets::default();
        assert!(with_cap.has_effective(tessera_env::capabilities::CAP_SYS_NICE));
        assert!(!without_cap.has_effective(tessera_env::capabilities::CAP_SYS_NICE));
    }

    #[test]
    fn cgroup_v2_memory_low_clamping_is_diagnosed_when_unit_requests_protection() {
        const FLOOR: u64 = 256 * 1024 * 1024;
        // Full propagated chain: silent.
        let full_chain = Privilege {
            memory_low_chain: vec![
                ("user.slice".into(), FLOOR),
                ("user-1000.slice".into(), FLOOR),
                ("user@1000.service".into(), FLOOR),
                ("session.slice".into(), FLOOR),
                ("tessera.service".into(), FLOOR),
            ],
            ..granted()
        };
        assert_eq!(diagnosis(&full_chain, &full_plan()), None);

        // Bare TTY / dev shell where leaf requests 0: silent.
        let unrequested = Privilege {
            memory_low_chain: vec![
                ("user.slice".into(), 0),
                ("user-1000.slice".into(), 0),
                ("session-2.scope".into(), 0),
            ],
            ..granted()
        };
        assert_eq!(diagnosis(&unrequested, &full_plan()), None);

        // Stock distro where `tessera.service` requests 256M but ancestors are 0: diagnosed.
        let clamped = Privilege {
            memory_low_chain: vec![
                ("user.slice".into(), 0),
                ("user-1000.slice".into(), 0),
                ("user@1000.service".into(), FLOOR),
                ("session.slice".into(), 0),
                ("tessera.service".into(), FLOOR),
            ],
            ..granted()
        };
        let message = diagnosis(&clamped, &full_plan())
            .expect("clamped ancestor memory.low must be diagnosed");
        assert!(message.contains("user.slice=0"), "{message}");
        assert!(message.contains("user-1000.slice=0"), "{message}");
        assert!(message.contains("session.slice=0"), "{message}");
        assert!(!message.contains("user@1000.service=0"), "{message}");
        assert!(
            message.contains("50-tessera-compositor-memory.conf"),
            "{message}"
        );
        assert!(
            message.contains("session.slice.d/50-tessera-compositor.conf"),
            "{message}"
        );
    }

    #[test]
    fn cgroup_v2_cpu_weight_dilution_by_parent_slice_is_diagnosed() {
        let aligned = Privilege {
            cpu_weight_pair: Some(("session.slice".into(), 1000, 1000)),
            ..granted()
        };
        assert_eq!(diagnosis(&aligned, &full_plan()), None);

        let unrequested = Privilege {
            cpu_weight_pair: Some(("session.slice".into(), 100, 100)),
            ..granted()
        };
        assert_eq!(diagnosis(&unrequested, &full_plan()), None);

        let diluted = Privilege {
            cpu_weight_pair: Some(("session.slice".into(), 100, 1000)),
            ..granted()
        };
        let message = diagnosis(&diluted, &full_plan())
            .expect("session.slice at default cpu.weight=100 must be diagnosed");
        assert!(message.contains("cpu.weight=1000"), "{message}");
        assert!(
            message.contains("session.slice has cpu.weight=100"),
            "{message}"
        );
        assert!(
            message.contains("session.slice.d/50-tessera-compositor.conf"),
            "{message}"
        );
    }

    #[test]
    fn cgroup_v2_path_and_memory_low_parsers_handle_standard_formats() {
        let proc = "12:memory:/legacy\n0::/user.slice/user-1000.slice/user@1000.service/session.slice/tessera.service\n";
        assert_eq!(
            parse_cgroup_v2_path(proc),
            Some("/user.slice/user-1000.slice/user@1000.service/session.slice/tessera.service")
        );
        assert_eq!(parse_cgroup_v2_path("0::/\n"), None);
        assert_eq!(parse_memory_low_bytes("max\n"), Some(u64::MAX));
        assert_eq!(parse_memory_low_bytes("268435456\n"), Some(268_435_456));
        assert_eq!(parse_memory_low_bytes("0\n"), Some(0));
        assert_eq!(parse_memory_low_bytes("bogus"), None);
    }

    #[test]
    fn unbounded_or_overly_tight_rttime_is_diagnosed_when_rt_is_granted() {
        let unbounded = Privilege {
            rtprio: 50,
            rttime: UNLIMITED,
            ..granted()
        };
        let message = diagnosis(&unbounded, &full_plan())
            .expect("granted RLIMIT_RTPRIO without bounded RLIMIT_RTTIME must be diagnosed");
        assert!(message.contains("LimitRTTIME=2000000"), "{message}");
        // Nested sessions do not request realtime and stay silent.
        assert_eq!(diagnosis(&unbounded, &nested_plan()), None);

        let too_tight = Privilege {
            rtprio: 50,
            rttime: 200_000,
            ..granted()
        };
        let tight_msg = diagnosis(&too_tight, &full_plan())
            .expect("RLIMIT_RTTIME below 500ms frame watchdog budget must be diagnosed");
        assert!(tight_msg.contains("RLIMIT_RTTIME=200000"), "{tight_msg}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_v2_readers_parse_memory_low_chain_and_cpu_weight_pair_from_disk() {
        let dir = tempfile::tempdir().expect("create mock cgroup root");
        let leaf = dir
            .path()
            .join("user.slice/user-1000.slice/user@1000.service/session.slice/tessera.service");
        std::fs::create_dir_all(&leaf).unwrap();
        let ancestors = [
            "user.slice",
            "user.slice/user-1000.slice",
            "user.slice/user-1000.slice/user@1000.service",
            "user.slice/user-1000.slice/user@1000.service/session.slice",
            "user.slice/user-1000.slice/user@1000.service/session.slice/tessera.service",
        ];
        for rel in ancestors {
            std::fs::write(dir.path().join(rel).join("memory.low"), "268435456\n").unwrap();
        }
        std::fs::write(
            dir.path()
                .join("user.slice/user-1000.slice/user@1000.service/session.slice/cpu.weight"),
            "100\n",
        )
        .unwrap();
        std::fs::write(leaf.join("cpu.weight"), "1000\n").unwrap();

        let cgroup_path =
            "/user.slice/user-1000.slice/user@1000.service/session.slice/tessera.service";
        let mem_chain = read_memory_low_chain(dir.path(), cgroup_path);
        assert_eq!(mem_chain.len(), 5);
        assert_eq!(clamped_memory_low_ancestors(&mem_chain), None);

        let cpu_pair = read_cpu_weight_pair(dir.path(), cgroup_path);
        assert_eq!(cpu_pair, Some(("session.slice".into(), 100, 1000)));
        assert_eq!(
            clamped_cpu_weight_parent(cpu_pair.as_ref()),
            Some((1000, "session.slice".into(), 100))
        );
    }
}
