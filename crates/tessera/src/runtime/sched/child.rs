//! Restore affinity and ordinary scheduling between fork and exec.
#[cfg(target_os = "linux")]
use super::topology::CPU_SETSIZE;
use super::{plan::SchedPlan, threads::global_plan};

/// Release a child's inherited CPU affinity back to `plan`'s full available
/// set.
///
/// `[INV-ARCH-96]` A child process inherits the **forking thread's** affinity
/// mask, not the process's original one. Launching a client from the frame
/// thread — or from any thread the plan pinned — would hand that client a
/// single-CPU mask and force the entire application onto the compositor's
/// dedicated core, which is the exact starvation the pin exists to prevent.
///
/// Every `pre_exec` closure that spawns a child must call this before `exec`.
/// It is async-signal-safe: one `sched_setaffinity(2)`, no allocation.
///
/// The `Result` is always `Ok`: widening a CPU mask to the set the process
/// already ran on cannot fail in a way that matters, and a launch that refuses
/// to start because an affinity write returned `EPERM` would be strictly worse
/// than one that starts with an inherited mask. The shape exists so the
/// function can be passed directly to `CommandExt::pre_exec`.
#[cfg(target_os = "linux")]
pub fn release_inherited_affinity(plan: &SchedPlan) -> std::io::Result<()> {
    let Some(available) = plan.available_cpus().filter(|cpus| !cpus.is_empty()) else {
        return Ok(());
    };
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    unsafe { libc::CPU_ZERO(&mut set) };
    for cpu in available {
        if *cpu < CPU_SETSIZE {
            unsafe { libc::CPU_SET(*cpu, &mut set) };
        }
    }
    let size = std::mem::size_of::<libc::cpu_set_t>();
    // SAFETY: `set` is a fully initialised cpu_set_t of `size` bytes, and this
    // runs in the forked child before `exec`, where only async-signal-safe
    // calls are permitted.
    let _ = unsafe { libc::sched_setaffinity(0, size, &set) };
    Ok(())
}

/// Non-Linux builds have no affinity to release.
#[cfg(not(target_os = "linux"))]
pub fn release_inherited_affinity(plan: &SchedPlan) -> std::io::Result<()> {
    let _ = plan;
    Ok(())
}

// Short interactive bursts (input, rendering and driver submissions) share
// one refresh budget. Request a shorter fair-class slice for supervised UI
// children only. This is a latency hint, not a CPU reservation. Linux may
// ignore sched_runtime for SCHED_OTHER or reject it on older kernels.
#[cfg(target_os = "linux")]
const UI_SLICE_NS: u64 = 250_000;

#[cfg(target_os = "linux")]
fn try_ui_schedule(nice: i32) -> bool {
    let attr = libc::sched_attr {
        size: std::mem::size_of::<libc::sched_attr>() as u32,
        sched_policy: libc::SCHED_OTHER as u32,
        sched_flags: 0,
        sched_nice: nice,
        sched_priority: 0,
        sched_runtime: UI_SLICE_NS,
        sched_deadline: 0,
        sched_period: 0,
    };
    // SAFETY: direct Linux syscall on the calling thread. The kernel reads
    // the initialized version-zero structure synchronously. No allocation,
    // logging or locks are permitted in the forked child.
    unsafe { libc::syscall(libc::SYS_sched_setattr, 0, &attr, 0) == 0 }
}

/// Prepare a supervised session child (`tessera-shell`, `tessera-lock`,
/// `tessera-idle`) between `fork` and `exec`.
///
/// Releases any inherited CPU affinity mask, ensures `SCHED_OTHER`, and sets
/// `target_nice` (e.g. `-5` for interactive shell/lock UI so compile storms in
/// `app.slice` cannot starve the Dock/HUD, or `0` for background session
/// daemons). If a negative `target_nice` is rejected by the kernel (missing
/// `RLIMIT_NICE`), falls back to `nice 0`.
///
/// Async-signal-safe: invokes only `sched_setaffinity(2)`,
/// `sched_setattr(2)`, `sched_setscheduler(2)`, and `setpriority(2)` without allocation.
#[cfg(target_os = "linux")]
pub fn prepare_supervised_child(plan: &SchedPlan, target_nice: i32) -> std::io::Result<()> {
    let _ = release_inherited_affinity(plan);
    let clamped = target_nice.clamp(-20, 19);
    if clamped < 0 && try_ui_schedule(clamped) {
        return Ok(());
    }
    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: direct async-signal-safe syscalls between fork and exec.
    unsafe {
        let _ = libc::sched_setscheduler(0, libc::SCHED_OTHER, &param);
        if libc::setpriority(libc::PRIO_PROCESS, 0, clamped) != 0 && clamped < 0 {
            let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 0);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn prepare_supervised_child(plan: &SchedPlan, target_nice: i32) -> std::io::Result<()> {
    let _ = (plan, target_nice);
    Ok(())
}

/// [`prepare_supervised_child`] against the process-wide plan armed at startup.
pub fn prepare_supervised_child_for_global_plan(target_nice: i32) -> std::io::Result<()> {
    prepare_supervised_child(global_plan(), target_nice)
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::{plan::MemoryLock, threads::mark_session_spawner};
    #[test]
    fn test_inv_arch_96_child_affinity_release_is_always_ok() {
        // The `pre_exec` contract: this must never fail a launch, because a
        // client that starts with an inherited pin is strictly better than one
        // that refuses to start.
        assert!(prepare_supervised_child_for_global_plan(0).is_ok());
    }

    /// `[INV-ARCH-96]` end-to-end: a child forked by a pinned thread inherits
    /// that one-CPU mask, and [`release_inherited_affinity`] widens it back to
    /// the plan's full set before `exec`.
    ///
    /// Runs the experiment on a thread the test itself pins, so it works even
    /// when the test runner is already confined to one CPU.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_inv_arch_96_a_pinned_threads_child_escapes_the_pin() {
        use std::os::unix::process::CommandExt;

        // A plan whose available set is every CPU, independent of the ambient
        // affinity the test runner inherited.
        let plan = SchedPlan::detect(true, true, 10, -10, MemoryLock::Current);
        let Some(available) = plan
            .available_cpus()
            .map(<[usize]>::to_vec)
            .filter(|cpus| cpus.len() > 1)
        else {
            // A genuinely single-CPU environment cannot express the property.
            return;
        };

        let handle = std::thread::spawn(move || {
            // Pin this thread to exactly one CPU, imitating the frame loop.
            let pinned = vec![available[0]];
            let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
            unsafe { libc::CPU_ZERO(&mut set) };
            unsafe { libc::CPU_SET(available[0], &mut set) };
            let size = std::mem::size_of::<libc::cpu_set_t>();
            // SAFETY: `set` is a fully initialised cpu_set_t.
            assert_eq!(unsafe { libc::sched_setaffinity(0, size, &set) }, 0);

            let plan_for_child = plan.clone();
            let mut spoiled = std::process::Command::new("sh");
            spoiled
                .arg("-c")
                .arg("grep Cpus_allowed_list /proc/self/status");
            // SAFETY: `pre_exec` runs between fork and exec; the closure calls
            // one async-signal-safe syscall and allocates nothing.
            unsafe {
                spoiled.pre_exec(move || release_inherited_affinity(&plan_for_child));
            }
            let inherited = spoiled.output().expect("spawn without release");
            let inherited = String::from_utf8_lossy(&inherited.stdout).into_owned();

            let plan_for_child = plan.clone();
            let mut released = std::process::Command::new("sh");
            released
                .arg("-c")
                .arg("grep Cpus_allowed_list /proc/self/status");
            // SAFETY: as above.
            unsafe {
                released.pre_exec(move || release_inherited_affinity(&plan_for_child));
            }
            // The first command also applies the release, so compare against a
            // child that inherits the pin with no hook at all.
            let bare = std::process::Command::new("sh")
                .arg("-c")
                .arg("grep Cpus_allowed_list /proc/self/status")
                .output()
                .expect("spawn bare child");
            let bare = String::from_utf8_lossy(&bare.stdout).into_owned();
            let released = released.output().expect("spawn with release");
            let released = String::from_utf8_lossy(&released.stdout).into_owned();
            (pinned, bare, inherited, released, available)
        });

        let (pinned, bare, _, released, available) = handle.join().expect("experiment thread");
        let mask_of = |line: &str| {
            line.trim()
                .strip_prefix("Cpus_allowed_list:")
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        // The bare child inherited the thread's single-CPU pin.
        assert_eq!(mask_of(&bare), pinned[0].to_string());
        // The released child owns every CPU the plan knew about.
        let released_mask = mask_of(&released);
        assert!(
            released_mask.contains('-') || released_mask.split(',').count() == available.len(),
            "expected the full CPU set {available:?}, got {released_mask:?}"
        );
        assert_ne!(released_mask, mask_of(&bare));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn supervised_child_from_session_spawner_is_never_trapped_at_background_nice() {
        use std::os::unix::process::CommandExt;

        let handle = std::thread::spawn(|| {
            mark_session_spawner();
            let mut cmd = std::process::Command::new("sh");
            cmd.arg("-c").arg("awk '{print $19, $41}' /proc/self/stat");
            // SAFETY: `prepare_supervised_child_for_global_plan` invokes only
            // async-signal-safe syscalls.
            unsafe {
                cmd.pre_exec(|| prepare_supervised_child_for_global_plan(-5));
            }
            let out = cmd.output().expect("spawn supervised child");
            let text = String::from_utf8_lossy(&out.stdout);
            let mut parts = text.split_whitespace();
            let nice: i32 = parts.next().expect("nice").parse().expect("parse nice");
            let policy: i32 = parts.next().expect("policy").parse().expect("parse policy");
            (nice, policy)
        });
        let (nice, policy) = handle.join().expect("spawner test thread");
        assert_eq!(
            policy,
            libc::SCHED_OTHER,
            "supervised UI child must run under SCHED_OTHER"
        );
        assert!(
            nice <= 0,
            "supervised UI child must be nice -5 (privileged) or 0 (unprivileged), never trapped at +10; got {nice}"
        );
    }
}
