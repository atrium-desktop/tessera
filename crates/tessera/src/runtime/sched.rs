//! Scheduling and realtime integration for the compositor frame loop.
//!
//! The frame loop runs on the main thread of the compositor. If that thread
//! shares a runqueue with a CPU-saturating workload (a `cargo build`, a
//! desktop-app scan), the frame cadence collapses and the whole desktop
//! stutters. This module is the glue that turns the `[compositor]` config into
//! a [`core::SchedPlan`], applies it to the frame thread at the exact
//! main-thread boundary, arms a [`core::DeadlineWatchdog`] so a
//! starved loop is observable, and tags the background threads that feed the
//! frame loop.

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod core;
mod delegation;

pub(crate) use core::{
    DeadlineWatchdog, SchedPlan, ThreadRole, arm_global_plan, mark_background, mark_frame_feeder,
    release_inherited_affinity_to_global_plan,
};

/// Resolve the scheduling knobs from the `[compositor]` config into a
/// [`SchedPlan`].
///
/// `compositor.realtime` is an opt-in master switch: when off (or when running
/// a nested development session inside an outer Wayland compositor), the frame
/// loop keeps the process's inherited scheduling class and multi-core CPU mask
/// so it never pins itself onto the single dedicated CPU core owned at
/// `SCHED_FIFO` by the outer host compositor. When on for a bare-metal DRM
/// session, the plan pins and elevates the frame thread. The plan is computed
/// **once at startup** so the frame/feeder/background split stays coherent
/// across worker restarts.
pub(super) fn plan_from_config(
    config: Option<&tessera_config::Config>,
    nested: bool,
) -> core::SchedPlan {
    let cfg = config.map(|c| c.compositor.clone()).unwrap_or_default();
    if nested || !cfg.realtime {
        // Realtime off or nested preview session: report a plan that does not
        // pin/elevate, leaving scheduling and affinity untouched.
        return core::SchedPlan::disabled();
    }
    let s = &cfg.scheduling;
    let pin_frame = s.pin_frame;
    let rt_priority = s.rt_priority as i32;
    let frame_nice = s.frame_nice;
    let mut plan = core::SchedPlan::detect(pin_frame, rt_priority, frame_nice);
    // A user-specified pin CPU takes precedence over the auto-detected lowest
    // online CPU.
    if let Some(cpu) = s.pin_cpu {
        plan = plan.with_frame_pin(cpu);
    }
    plan
}

/// Arm and return a deadline watchdog for the frame loop. `watchdog_ms == 0`
/// disables the watchdog (returns `None`).
pub(super) fn watchdog_from_config(
    config: Option<&tessera_config::Config>,
) -> Option<core::DeadlineWatchdog> {
    let cfg = config.map(|c| c.compositor.clone()).unwrap_or_default();
    if !cfg.realtime || cfg.scheduling.watchdog_ms == 0 {
        return None;
    }
    Some(core::DeadlineWatchdog::new(
        std::time::Duration::from_millis(cfg.scheduling.watchdog_ms),
    ))
}

/// Apply the frame-loop realtime/pin schedule to the **calling** thread. Must
/// be called once at the top of `run_loop` so the frame thread is configured
/// before the first frame.
///
/// When the config has realtime disabled this is a no-op.
pub(super) fn arm_frame_thread(plan: &core::SchedPlan) {
    if plan.realtime_enabled() {
        core::make_current_frame_thread(plan);
    }
}

/// Verify that the kernel grants the privileges the plan needs, and log one
/// actionable diagnosis when it does not (ADR-0280).
///
/// The grant is inherited, not declared: `LimitRTPRIO` / `LimitNICE` /
/// `LimitMEMLOCK` on `tessera.service` are clamped by the user manager's hard
/// limits, so a session can be configured for realtime and still run without
/// it. Checking the effective limits once at startup turns that silent
/// degradation into a named, fixable condition.
pub(super) fn verify_delegation(plan: &core::SchedPlan) {
    delegation::report(plan);
}

/// Lock the compositor's memory so background-IO pressure (and hence swap
/// latency) cannot push the frame path out to disk. Best-effort; needs an
/// unlimited `RLIMIT_MEMLOCK`, which [`verify_delegation`] reports when the
/// session did not inherit one.
pub(super) fn lockdown_frame_memory() {
    core::lockdown_memory();
}
