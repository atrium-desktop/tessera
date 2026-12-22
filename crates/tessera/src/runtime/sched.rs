//! Frame scheduling, worker priorities and startup resource limits.
//! Frame deadlines measure wall time. Linux RLIMIT_RTTIME independently
//! bounds uninterrupted realtime CPU execution.
mod child;
mod deadline;
mod delegation;
mod memory;
mod plan;
#[cfg(target_os = "linux")]
mod realtime;
mod threads;
mod topology;

pub(crate) use child::prepare_supervised_child_for_global_plan;
pub(crate) use deadline::DeadlineWatchdog;
pub(crate) use plan::ThreadRole;
use plan::{MemoryLock, SchedPlan};
pub(crate) use threads::{
    arm_global_plan, mark_background, mark_frame_feeder, mark_session_spawner,
};

pub(super) fn report_realtime_demotion() {
    #[cfg(target_os = "linux")]
    realtime::report_demotion();
}

/// Resolve the scheduling knobs from the `[compositor]` config into a
/// [`SchedPlan`].
///
/// `compositor.realtime` is an opt-in master switch for the *privileged*
/// half of the plan. When it is off — or when the session is a nested
/// development run inside an outer Wayland compositor — the frame loop drops
/// the realtime class and the dedicated CPU pin, because taking either from
/// the host is not a nested session's to take. It keeps the configured nice
/// level ([`SchedPlan::without_privileged_elevation`]): that needs no
/// privilege, and it is what keeps the loop responsive while a compile runs,
/// which is the whole point of the layer. The plan is computed **once at
/// startup** so the frame/feeder/background split stays coherent across
/// worker restarts.
pub(super) fn plan_from_config(config: Option<&tessera_config::Config>, nested: bool) -> SchedPlan {
    let cfg = config.map(|c| c.compositor.clone()).unwrap_or_default();
    let s = &cfg.scheduling;
    let memory_lock = match s.memory_lock {
        tessera_config::MemoryLockConfig::Current => MemoryLock::Current,
        tessera_config::MemoryLockConfig::All => MemoryLock::All,
        tessera_config::MemoryLockConfig::Off => MemoryLock::Off,
    };
    let mut plan = SchedPlan::detect(
        cfg.realtime,
        s.pin_frame,
        s.rt_priority as i32,
        s.frame_nice,
        memory_lock,
    );
    // A user-specified pin CPU takes precedence over the auto-detected
    // preferred core.
    if let Some(cpu) = s.pin_cpu {
        plan = plan.with_frame_pin(cpu);
    }
    if nested {
        return plan.without_privileged_elevation();
    }
    plan
}

/// Arm and return a deadline watchdog for the frame loop. `watchdog_ms == 0`
/// disables the watchdog (returns `None`).
///
/// The watchdog is an observability primitive independent of whether realtime
/// scheduling is enabled: non-realtime and nested sessions need stall
/// attribution just as much as realtime DRM sessions.
pub(super) fn watchdog_from_config(
    config: Option<&tessera_config::Config>,
) -> Option<DeadlineWatchdog> {
    let cfg = config.map(|c| c.compositor.clone()).unwrap_or_default();
    if cfg.scheduling.watchdog_ms == 0 {
        return None;
    }
    Some(DeadlineWatchdog::new(std::time::Duration::from_millis(
        cfg.scheduling.watchdog_ms,
    )))
}

/// Apply the frame-loop scheduling policy and optional CPU pin to the
/// **calling** thread while initialization privileges (`CAP_SYS_NICE` or
/// delegated `RLIMIT_RTPRIO`/`RLIMIT_NICE`) are still active.
///
/// Called immediately after Vulkan device creation and immediately before
/// [`tessera_env::capabilities::drop_all_and_log`] permanently clears all
/// process capabilities — before any worker thread or child process is spawned.
/// Always applies: even an unprivileged session receives its configured nice.
pub(super) fn arm_frame_thread_policy(plan: &SchedPlan) {
    threads::apply_role(plan, ThreadRole::Frame);
}

/// Bound `RLIMIT_RTTIME` at frame-loop entry. Realtime promotion already
/// installs the demotion handler for limits inherited at login.
///
/// Requires zero capabilities (lowering `RLIMIT_RTTIME` is unprivileged), so it
/// safely runs after `CAP_SYS_NICE` has been permanently dropped.
pub(super) fn arm_frame_watchdog() {
    #[cfg(target_os = "linux")]
    realtime::arm_if_realtime();
}

/// Verify that the kernel grants the privileges the plan needs, and log one
/// actionable diagnosis when it does not (ADR-0280).
///
/// The grant is inherited, not declared: `LimitRTPRIO` / `LimitNICE` /
/// `LimitMEMLOCK` / `LimitRTTIME` on `tessera.service` are bounded by the user
/// manager's hard limits, so a session can be configured for realtime and still
/// run without it. Checking the effective limits once at startup turns that
/// silent degradation into a named, fixable condition. Only the limits the plan
/// actually needs are checked, so a session that asked for nothing privileged
/// is never told to install anything.
pub(super) fn verify_delegation(plan: &SchedPlan) {
    delegation::report(plan);
}

/// Lock the compositor's resident memory so background-IO pressure (and hence
/// swap latency) cannot push the frame path out to disk. Best-effort;
/// `MemoryLock::Current` needs a bounded `RLIMIT_MEMLOCK` (`512M`, ADR-0306)
/// and `MemoryLock::All` requires `unlimited`, which [`verify_delegation`]
/// reports when the session did not inherit enough headroom.
pub(super) fn lockdown_frame_memory(plan: &SchedPlan) {
    memory::lockdown_memory(plan.memory_lock());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_stays_armed_when_realtime_disabled_and_disables_at_zero() {
        let cfg = tessera_config::Config::parse(
            "schema_version = 2\n[compositor]\nrealtime = false\n[compositor.scheduling]\nwatchdog_ms = 50\n",
        )
        .expect("valid config");
        let armed = watchdog_from_config(Some(&cfg)).expect("watchdog should arm when > 0");
        assert_eq!(armed.budget(), std::time::Duration::from_millis(50));

        let mut disabled = cfg;
        disabled.compositor.realtime = true;
        disabled.compositor.scheduling.watchdog_ms = 0;
        assert!(watchdog_from_config(Some(&disabled)).is_none());
    }
}
