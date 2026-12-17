//! # tessera-sched
//!
//! Realtime scheduling and CPU-pinning for the compositor frame loop.
//!
//! A Wayland compositor renders every frame on a single event-loop thread. If
//! that thread shares a runqueue with a CPU-saturating workload — a `cargo
//! build`, a desktop-app scan, an icon decode storm — the frame cadence
//! collapses and the *entire desktop* (cursor, windows, shell chrome) stutters.
//! Classical CPU scheduling favors the greedy worker, not the latency-sensitive
//! compositor, so well-designed display servers deliberately elevate the
//! frame thread above the crowd (KWin/Sway do this with `SCHED_FIFO`/nice and
//! CPU pinning).
//!
//! This crate encodes that contract precisely and defensively:
//!
//! 1. **Priority raise** — raise only the frame thread to bounded `SCHED_RR`
//!    (`SCHED_RESET_ON_FORK`), falling back to negative `nice` as privileges
//!    fade. `FrameFeeder` threads (capture encoding, wallpaper video decode)
//!    stay in `SCHED_OTHER` at elevated `nice -5` so heavy codecs never enter
//!    the realtime class or starve the kernel. Every failure is *logged, not
//!    fatal* (a compositor must start even unprivileged); `super::delegation`
//!    reports the shortfall once at startup with the exact remediation, so the
//!    per-syscall path stays at debug level.
//! 2. **CPU pinning** — pin the frame loop to a dedicated logical CPU (or a
//!    pinned mask) and stage every background thread onto the remaining
//!    cores, so a compile storm's worker threads cannot steal the render core.
//! 3. **Lockdown** — `mlockall` the process so background-IO ballooning cannot
//!    push the frame path out to swap.
//!
//! All of it is Linux-only and degrades to a clean no-op elsewhere so the
//! workspace stays portable and unit-testable.
//!
//! ## Thread roles
//!
//! Threads that feed the frame loop get priority; pure-background work is
//! *de-prioritized* so it never competes with presentation. The taxonomy:
//!
//! - [`ThreadRole::Frame`] — the compositor's own event/render loop (must be
//!   elevated above every other process on the system).
//! - [`ThreadRole::FrameFeeder`] — threads whose output is consumed *by every
//!   frame* (capture readback/encode, wallpaper-video decode). Elevated, but
//!   below the frame thread.
//! - [`ThreadRole::Background`] — extension/scan/dbus work (app catalog scan,
//!   bluetooth, casting, tray, status probes). **De-prioritized** to keep it
//!   off the frame thread's pinned CPU.

use std::sync::OnceLock;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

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
fn global_plan() -> &'static SchedPlan {
    GLOBAL_PLAN.get_or_init(SchedPlan::inert)
}

/// Which part of the compositor a thread serves. Priority is staged so the
/// frame loop always wins the runqueue, its feeders come second, and
/// background work is pushed to the leftover cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadRole {
    /// The compositor's single event/render/present loop. Highest priority;
    /// pinned to a dedicated CPU.
    Frame,
    /// A thread whose output the frame loop consumes (capture encode,
    /// wallpaper-video decode). Elevated below [`ThreadRole::Frame`].
    FrameFeeder,
    /// Background extension/scan/dbus work. De-prioritized and kept off the
    /// frame thread's pinned CPU.
    Background,
}

/// The concrete scheduling policy applied to a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedPolicy {
    /// `SCHED_RR` — bounded realtime with round-robin fairness. Used solely
    /// for the compositor frame thread.
    RoundRobin,
    /// Ordinary `SCHED_OTHER` (EEVDF) with an adjusted nice value.
    Other,
}

/// A per-thread CPU pin (logical CPU indices), reserved for a role.
#[derive(Debug, Clone)]
pub struct Pin {
    /// Logical CPU indices allowed for this thread, in ascending order.
    cpus: Vec<usize>,
}

impl Pin {
    fn new(cpus: Vec<usize>) -> Option<Self> {
        (!cpus.is_empty()).then_some(Self { cpus })
    }

    /// Logical CPUs this pin allows.
    pub fn cpus(&self) -> &[usize] {
        &self.cpus
    }
}

/// How much of the process's memory the compositor locks against swapping.
///
/// `MCL_FUTURE` — locking every allocation the process ever makes — is a
/// **process-wide** commitment that also removes the kernel's ability to
/// reclaim this process's pages. Enabling it while a compile or link is
/// ballooning the page cache is counterproductive: the compositor's own
/// growth becomes unreclaimable at exactly the moment the system is short of
/// memory, and the swap pressure that remains is pushed onto everything else.
/// The frame path's hot set is resident at startup, so `Current` is the
/// default; `All` stays available for a session that has measured the need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemoryLock {
    /// Lock only what is already resident at startup (`MCL_CURRENT`).
    #[default]
    Current,
    /// Lock current and every future page (`MCL_CURRENT | MCL_FUTURE`).
    All,
    /// Do not lock memory at all.
    Off,
}

/// The frame loop's scheduling class, as one value.
///
/// This is the *decision*; [`SchedPlan`] carries it plus the topology it was
/// resolved against. Keeping them separate is what lets a nested session state
/// "no realtime, no pin" without pretending the whole layer is disabled — the
/// frame thread still gets the nice level it asked for, because that needs no
/// privilege and still matters under load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameClass {
    /// Bounded `SCHED_RR` at the configured priority (optional CPU pin).
    /// Requires delegated `RLIMIT_RTPRIO` or startup `CAP_SYS_NICE`.
    Realtime,
    /// Ordinary scheduling, optionally at a lowered nice. Always applicable.
    Unprivileged,
}

/// A parsed, validated scheduling plan for the process.
///
/// The plan is computed once at startup and then applied to each thread as it
/// is (re)configured, keeping the frame/feeder/background split coherent even
/// across worker restarts.
///
/// `frame_class` and `frame_mask` are independent: a session can ask for the
/// nice level without realtime, or for realtime without a pin. They were once
/// a single `enabled` flag, which made any nested session — including the
/// documented development loop — silently drop the nice level too, so the
/// frame loop lost its only protection exactly where a compile was most
/// likely.
#[derive(Debug, Clone)]
pub struct SchedPlan {
    frame_class: FrameClass,
    /// Dedicated logical CPU for the frame loop, when pinning is enabled.
    /// `None` means "leave the frame thread on whatever runqueue".
    frame_cpu: Option<usize>,
    /// Full set of logical CPUs the frame thread may run on (>= `frame_cpu`).
    frame_mask: Option<Vec<usize>>,
    /// All logical CPUs available to the process.
    available: Option<Vec<usize>>,
    /// Realtime priority requested for the frame thread (`SCHED_RR` level).
    rt_priority: i32,
    /// Nice for the frame thread's ordinary-scheduling path.
    frame_nice: i32,
    /// Fan-out of the remaining CPUs for feeder/background threads.
    rest: Vec<usize>,
    /// How much of the heap to lock.
    memory_lock: MemoryLock,
}

impl SchedPlan {
    /// A plan that changes nothing: inherited scheduling class, no pin, no
    /// nice adjustment, no memory lock. Reserved for callers that explicitly
    /// want scheduling left alone (tests, non-compositor entry points).
    pub fn inert() -> Self {
        Self {
            frame_class: FrameClass::Unprivileged,
            frame_cpu: None,
            frame_mask: None,
            available: None,
            rt_priority: 0,
            frame_nice: 0,
            rest: Vec::new(),
            memory_lock: MemoryLock::Off,
        }
    }

    /// Build a plan from the host's online CPU topology.
    ///
    /// - `realtime` selects [`FrameClass::Realtime`] (with the privilege
    ///   fallbacks in [`apply_role`]) instead of [`FrameClass::Unprivileged`].
    /// - `pin` pins the frame thread to one dedicated logical CPU. It is
    ///   deliberately **off by default**: the frame loop is serial and needs
    ///   the whole machine's capacity for its one burst of work, and a
    ///   single-CPU mask turns every scheduling hiccup into a dropped frame
    ///   (see [`SchedPlan::detect`]'s note).
    /// - `rt_priority` is the `SCHED_RR` level (1..=99; kept modest so the
    ///   compositor never stacks above kernel critical tasks).
    /// - `frame_nice` is the frame thread's nice (-20..=19) on the
    ///   ordinary-scheduling path. It applies in *both* classes.
    pub fn detect(
        realtime: bool,
        pin: bool,
        rt_priority: i32,
        frame_nice: i32,
        memory_lock: MemoryLock,
    ) -> Self {
        let rt_priority = rt_priority.clamp(1, 99);
        let frame_nice = frame_nice.clamp(-20, 19);
        let available = detect_online_cpus().filter(|cpus| !cpus.is_empty());
        let (frame_mask, rest) = match (&available, pin) {
            (Some(cpus), true) => {
                let dedicated = preferred_frame_cpu(cpus);
                let rest = cpus
                    .iter()
                    .copied()
                    .filter(|cpu| *cpu != dedicated)
                    .collect::<Vec<_>>();
                (Some(vec![dedicated]), rest)
            }
            (Some(cpus), false) => (None, cpus.clone()),
            (None, _) => (None, Vec::new()),
        };
        Self {
            frame_class: if realtime {
                FrameClass::Realtime
            } else {
                FrameClass::Unprivileged
            },
            frame_cpu: frame_mask.as_ref().and_then(|m| m.first().copied()),
            frame_mask,
            available,
            rt_priority,
            frame_nice,
            rest,
            memory_lock,
        }
    }

    /// Drop realtime and the pin while keeping the frame thread's nice.
    ///
    /// Nested sessions cannot take a realtime slot or a dedicated core from
    /// the outer compositor that is compositing them; they can still ask the
    /// kernel for a lower nice, which is what keeps a nested session usable
    /// during a compile.
    pub fn without_privileged_elevation(mut self) -> Self {
        self.frame_class = FrameClass::Unprivileged;
        self.frame_cpu = None;
        self.frame_mask = None;
        if let Some(available) = self.available.clone() {
            self.rest = available;
        }
        self
    }

    /// The logical CPU reserved for the frame loop, if any.
    pub fn frame_cpu(&self) -> Option<usize> {
        self.frame_cpu
    }

    /// The configured RT priority level for the frame thread.
    pub fn rt_priority(&self) -> i32 {
        self.rt_priority
    }

    /// The frame loop's scheduling class.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn frame_class(&self) -> FrameClass {
        self.frame_class
    }

    /// Whether this plan asks for realtime scheduling.
    ///
    /// The kernel may still refuse; [`delegation`](super::delegation) reports
    /// that once. This answers the *request*.
    pub fn realtime_enabled(&self) -> bool {
        self.frame_class == FrameClass::Realtime
    }

    /// How much memory this plan locks.
    pub fn memory_lock(&self) -> MemoryLock {
        self.memory_lock
    }

    /// Override the dedicated frame CPU to a specific logical index. The
    /// frame mask becomes exactly `[cpu]` (if `cpu` is online) and the
    /// remaining CPUs are re-derived as the "rest" set.
    pub fn with_frame_pin(mut self, cpu: usize) -> Self {
        let available = self.available.clone().unwrap_or_default();
        if !available.contains(&cpu) {
            // The requested CPU is not in the affinity set (offline or
            // cpuset-forbidden); keep the auto-detected pin rather than
            // pinning to a forbidden core.
            return self;
        }
        self.frame_cpu = Some(cpu);
        self.frame_mask = Some(vec![cpu]);
        self.rest = available.into_iter().filter(|c| *c != cpu).collect();
        self
    }

    /// The pin for a given role.
    pub fn pin_for(&self, role: ThreadRole) -> Option<Pin> {
        match role {
            ThreadRole::Frame => Pin::new(self.frame_mask.clone()?),
            ThreadRole::FrameFeeder | ThreadRole::Background => Pin::new(if self.rest.is_empty() {
                self.available.clone()?
            } else {
                self.rest.clone()
            }),
        }
    }

    /// The concrete scheduling policy for a role, in precedence order.
    ///
    /// Realtime scheduling is restricted strictly to the single compositor
    /// frame thread (`SCHED_RR`); feeders (capture encode, video decode) stay
    /// in `SCHED_OTHER` at elevated `nice -5` so heavy codecs never compete in
    /// the realtime class or risk tripping `RLIMIT_RTTIME`.
    pub fn policy_for(&self, role: ThreadRole) -> SchedPolicy {
        match (self.frame_class, role) {
            (FrameClass::Realtime, ThreadRole::Frame) => SchedPolicy::RoundRobin,
            // Feeders and background workers never enter the realtime class.
            (_, ThreadRole::FrameFeeder | ThreadRole::Background) => SchedPolicy::Other,
            (FrameClass::Unprivileged, _) => SchedPolicy::Other,
        }
    }

    /// Target nice for a role.
    pub fn nice_for(&self, role: ThreadRole) -> i32 {
        match role {
            // The frame loop keeps its configured nice in *both* classes: this
            // is the protection a session without realtime privileges still
            // gets, and dropping it is how a nested session used to run at
            // parity with a `cargo build`.
            ThreadRole::Frame => self.frame_nice,
            // Feeders sit above ordinary `nice 0` applications and `+10`
            // background probes under EEVDF, strictly below the frame thread.
            ThreadRole::FrameFeeder => -5,
            ThreadRole::Background => 10,
        }
    }

    /// RT priority level for a role's realtime policy.
    pub fn rt_priority_for(&self, role: ThreadRole) -> i32 {
        match (self.frame_class, role) {
            // Only the frame thread enters the realtime class.
            (FrameClass::Realtime, ThreadRole::Frame) => self.rt_priority,
            _ => 0,
        }
    }
}

impl Default for SchedPlan {
    fn default() -> Self {
        Self::detect(true, false, 10, -10, MemoryLock::Current)
    }
}

/// Probe the set of *online* logical CPUs from `sched_getaffinity`.
fn detect_online_cpus() -> Option<Vec<usize>> {
    #[cfg(target_os = "linux")]
    {
        let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::cpu_set_t>();
        if unsafe { libc::sched_getaffinity(0, size, &mut set) } != 0 {
            return None;
        }
        let max = CPU_SETSIZE.min(1024);
        let cpus = (0..max)
            .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &set) })
            .collect::<Vec<_>>();
        if cpus.is_empty() { None } else { Some(cpus) }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ();
        None
    }
}

#[cfg(target_os = "linux")]
const CPU_SETSIZE: usize = 1024;

/// Choose the logical CPU the frame loop should own.
///
/// `[INV-ARCH-95]` The frame loop must not be pinned to a CPU whose SMT sibling
/// or IRQ affinity it shares with the desktop. `CPU 0` is the worst candidate
/// on almost every x86 machine: the 8259/IO-APIC legacy IRQs, the i8042, the
/// ACPI SCI, and every `kworker/0:*` land there, and its SMT sibling is often
/// a hot primary core. Pinning a latency-critical realtime thread to that
/// runqueue competes with interrupt delivery for the same physical core.
///
/// Query the hardware capacity score for a logical CPU on Linux.
///
/// 1. Reads `/sys/devices/system/cpu/cpu{cpu}/cpu_capacity` (EAS/heterogeneous capacity,
///    where P-cores are 1024, standard E-cores ~741, and low-power SoC E-cores ~294).
/// 2. If unavailable, reads `/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq`.
/// 3. Returns 1000 as neutral baseline when sysfs attributes are absent.
#[cfg(target_os = "linux")]
fn query_cpu_score(cpu: usize) -> u64 {
    let capacity_path = format!("/sys/devices/system/cpu/cpu{cpu}/cpu_capacity");
    if let Ok(content) = std::fs::read_to_string(capacity_path)
        && let Ok(cap) = content.trim().parse::<u64>()
    {
        return cap;
    }
    let freq_path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq");
    if let Ok(content) = std::fs::read_to_string(freq_path)
        && let Ok(freq) = content.trim().parse::<u64>()
    {
        return freq;
    }
    1000
}

#[cfg(not(target_os = "linux"))]
fn query_cpu_score(_cpu: usize) -> u64 {
    1000
}

/// Select the dedicated CPU for the compositor frame loop (INV-ARCH-95, ADR-0210).
///
/// Principles:
/// 1. An explicit `pin_cpu` from configuration overrides automatic detection.
/// 2. Never choose CPU 0 unless it is the only online core: CPU 0 carries legacy
///    interrupt delivery, IO-APIC routing, ACPI SCI, and kernel worker churn.
/// 3. On heterogeneous/hybrid architectures (Intel hybrid, AMD heterogeneous, ARM big.LITTLE),
///    select a full-capability Performance Core (P-Core). NEVER assign the latency-critical
///    frame loop to a Low-Power Island / SoC E-core (e.g. Arrow Lake Crestmont cores 14-15),
///    which run at half the clock rate and one-third the execution capacity.
/// 4. Break score ties by choosing the lowest non-zero index (e.g. CPU 1), placing the frame
///    loop on the first clean Performance Core.
fn preferred_frame_cpu(available: &[usize]) -> usize {
    debug_assert!(!available.is_empty(), "detect() rejects an empty set");
    if available.len() == 1 {
        return available[0];
    }
    let non_zero: Vec<usize> = available.iter().copied().filter(|&cpu| cpu != 0).collect();
    let candidates = if non_zero.is_empty() {
        available
    } else {
        &non_zero[..]
    };

    let mut best_cpu = candidates[0];
    let mut best_score = query_cpu_score(best_cpu);

    for &cpu in &candidates[1..] {
        let score = query_cpu_score(cpu);
        if score > best_score {
            best_score = score;
            best_cpu = cpu;
        }
    }

    best_cpu
}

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
    let Some(available) = plan.available.as_ref().filter(|cpus| !cpus.is_empty()) else {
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
        if plan.frame_class == FrameClass::Realtime {
            apply_sched_policy(plan, role);
        } else {
            set_other_nice(role, plan.nice_for(role));
        }
        if let Some(pin) = plan.pin_for(role) {
            apply_pin(&pin, role);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (plan, role);
    }
}

fn apply_sched_policy(plan: &SchedPlan, role: ThreadRole) {
    let policy = plan.policy_for(role);
    apply_sched_policy_fallback(plan, role, policy);
}

fn apply_sched_policy_fallback(plan: &SchedPlan, role: ThreadRole, policy: SchedPolicy) {
    match policy {
        SchedPolicy::RoundRobin => {
            let rt = plan.rt_priority_for(role);
            // `SCHED_RESET_ON_FORK` guarantees that applications, shells, and
            // helper processes forked from the compositor never inherit
            // realtime scheduling and compete at parity with the frame thread.
            if try_set_sched(libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, rt) {
                // The login session can already impose RLIMIT_RTTIME.
                // Protect startup too, before entering the frame loop.
                #[cfg(target_os = "linux")]
                install_sigxcpu_handler();
                log::info!("sched[{role}]: elevated to SCHED_RR priority {rt} (reset-on-fork)");
            } else {
                apply_sched_policy_fallback(plan, role, SchedPolicy::Other);
            }
        }
        SchedPolicy::Other => {
            // A thread spawned from the SCHED_RR frame loop inherits SCHED_RR
            // on Linux; explicitly demote back to SCHED_OTHER before adjusting
            // nice so feeders and background work never stay in RT.
            let _ = try_set_sched(libc::SCHED_OTHER, 0);
            let target_nice = plan.nice_for(role);
            set_other_nice(role, target_nice);
        }
    }
}

/// Soft/hard `RLIMIT_RTTIME` ceiling (microseconds) installed when the frame
/// thread enters `SCHED_FIFO`/`SCHED_RR` (ADR-0302 `[INV-ARCH-104]`). Bounds
/// continuous realtime CPU execution so a runaway frame-loop bug cannot lock a
/// core indefinitely.
#[cfg(target_os = "linux")]
const RTTIME_SOFT_US: libc::rlim_t = 500_000;
#[cfg(target_os = "linux")]
const RTTIME_HARD_US: libc::rlim_t = 1_000_000;

/// Compute a bounded `(rlim_cur, rlim_max)` pair for `RLIMIT_RTTIME` without
/// ever raising the existing hard limit (which would fail with `EPERM`).
#[cfg(target_os = "linux")]
fn bounded_rttime_limit(current: libc::rlimit) -> libc::rlimit {
    let hard = if current.rlim_max == libc::RLIM_INFINITY {
        RTTIME_HARD_US
    } else {
        current.rlim_max.min(RTTIME_HARD_US)
    };
    let soft = RTTIME_SOFT_US.min(hard);
    libc::rlimit {
        rlim_cur: soft,
        rlim_max: hard,
    }
}

/// Set by the `SIGXCPU` handler if the frame thread ever exceeds its soft
/// `RLIMIT_RTTIME` budget and is demoted back to `SCHED_OTHER`.
#[cfg(target_os = "linux")]
static RTTIME_DEMOTED: AtomicBool = AtomicBool::new(false);

/// One-time guard ensuring the `SIGXCPU` handler is installed before arming
/// `RLIMIT_RTTIME`.
#[cfg(target_os = "linux")]
static SIGXCPU_INSTALLED: std::sync::Once = std::sync::Once::new();

/// Async-signal-safe `SIGXCPU` handler: if a realtime frame loop ever hits the
/// soft `RLIMIT_RTTIME` ceiling, demote the calling thread cleanly back to
/// `SCHED_OTHER` instead of letting the kernel's default `SIGXCPU` action kill
/// the entire compositor session.
#[cfg(target_os = "linux")]
extern "C" fn handle_sigxcpu(_sig: libc::c_int) {
    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: `sched_setscheduler` on tid 0 is async-signal-safe and demotes
    // only the runaway realtime thread back to `SCHED_OTHER`.
    unsafe {
        let _ = libc::sched_setscheduler(0, libc::SCHED_OTHER, &param);
    }
    RTTIME_DEMOTED.store(true, Ordering::Relaxed);
}

/// Consume the one-shot flag indicating the kernel delivered `SIGXCPU` and the
/// frame thread was safely demoted back to `SCHED_OTHER`.
pub fn take_rttime_demoted_notice() -> bool {
    #[cfg(target_os = "linux")]
    {
        RTTIME_DEMOTED.swap(false, Ordering::Relaxed)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn install_sigxcpu_handler() {
    SIGXCPU_INSTALLED.call_once(|| {
        let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
        sa.sa_sigaction = handle_sigxcpu as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        // SAFETY: `sa` is initialized with an async-signal-safe handler and empty mask.
        unsafe {
            libc::sigemptyset(&mut sa.sa_mask);
            let _ = libc::sigaction(libc::SIGXCPU, &sa, std::ptr::null_mut());
        }
    });
}

#[cfg(target_os = "linux")]
fn install_rttime_watchdog() {
    install_sigxcpu_handler();
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `current` is an initialized `rlimit` struct; `getrlimit`/`setrlimit`
    // only read/write it.
    if unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut current) } != 0 {
        return;
    }
    let next = bounded_rttime_limit(current);
    let rc = unsafe { libc::setrlimit(libc::RLIMIT_RTTIME, &next) };
    if rc == 0 {
        log::info!(
            "sched[frame]: installed RLIMIT_RTTIME watchdog (soft={}ms, hard={}ms, SIGXCPU graceful demotion)",
            next.rlim_cur / 1000,
            next.rlim_max / 1000
        );
    } else {
        let err = std::io::Error::last_os_error();
        log::debug!("sched[frame]: setrlimit(RLIMIT_RTTIME) rejected: {err}");
    }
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

fn apply_pin(pin: &Pin, role: ThreadRole) {
    #[cfg(target_os = "linux")]
    {
        let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        unsafe { libc::CPU_ZERO(&mut set) };
        for cpu in &pin.cpus {
            if *cpu < CPU_SETSIZE {
                unsafe { libc::CPU_SET(*cpu, &mut set) };
            }
        }
        let size = std::mem::size_of::<libc::cpu_set_t>();
        let rc = unsafe { libc::sched_setaffinity(0, size, &set) };
        if rc == 0 {
            if role == ThreadRole::Frame {
                log::info!("sched[{role}]: pinned to dedicated CPU {:?}", pin.cpus());
            } else {
                log::debug!("sched[{role}]: pinned to CPUs {:?}", pin.cpus());
            }
        } else {
            let err = std::io::Error::last_os_error();
            log::warn!("sched[{role}]: sched_setaffinity rejected: {err}");
        }
    }
}

/// Lock the compositor's resident memory so background-IO pressure cannot push
/// the frame path out to disk.
///
/// Best-effort, and scoped by [`SchedPlan::memory_lock`]: `MCL_FUTURE` turns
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

/// Arm the kernel `RLIMIT_RTTIME` watchdog and `SIGXCPU` graceful demotion
/// handler if the calling thread is currently running under a realtime policy
/// (`SCHED_RR` or `SCHED_FIFO`).
///
/// Promotion already installs the handler for inherited limits. At loop
/// entry also cover inherited realtime policies and bound the kernel limits.
pub fn arm_rttime_watchdog_if_realtime() {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `sched_getscheduler(0)` queries the calling thread's policy.
        let policy = unsafe { libc::sched_getscheduler(0) };
        if policy < 0 {
            return;
        }
        let base = policy & !libc::SCHED_RESET_ON_FORK;
        if base == libc::SCHED_RR || base == libc::SCHED_FIFO {
            install_rttime_watchdog();
        }
    }
}

/// Convenience wrapper: apply the `Frame` role to the calling thread and
/// ensure the process-wide plan is armed.
pub fn make_current_frame_thread(plan: &SchedPlan) {
    arm_global_plan(plan.clone());
    apply_role(plan, ThreadRole::Frame);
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
            apply_pin(&pin, ThreadRole::Background);
        }
    }
}

/// Mark the calling thread as a `FrameFeeder` (capture/wallpaper), using the
/// process-wide plan armed at startup.
pub fn mark_frame_feeder() {
    apply_role(global_plan(), ThreadRole::FrameFeeder);
}

impl std::fmt::Display for ThreadRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            ThreadRole::Frame => "frame",
            ThreadRole::FrameFeeder => "frame-feeder",
            ThreadRole::Background => "background",
        };
        f.write_str(s)
    }
}

/// A per-thread deadline watchdog that observes frame execution and frame
/// pacing stalls under load.
///
/// Unlike naive timers that trip during normal idle sleeps, this watchdog
/// measures active frame execution time and inter-frame intervals while
/// animations or redraws are in-flight.
#[derive(Debug)]
pub struct DeadlineWatchdog {
    budget: std::time::Duration,
}

impl DeadlineWatchdog {
    /// Create a watchdog with the given stall budget.
    pub fn new(budget: std::time::Duration) -> Self {
        Self { budget }
    }

    /// Configured budget.
    pub fn budget(&self) -> std::time::Duration {
        self.budget
    }

    /// Check if a single frame iteration (processing input + layout + render)
    /// exceeded the stall budget.
    pub fn check_execution_stall(
        &self,
        elapsed: std::time::Duration,
    ) -> Option<std::time::Duration> {
        (elapsed > self.budget).then_some(elapsed)
    }

    /// Check if the interval between frames during active redraw/animation
    /// exceeded the stall budget.
    pub fn check_pacing_stall(
        &self,
        animating: bool,
        elapsed: std::time::Duration,
    ) -> Option<std::time::Duration> {
        (animating && elapsed > self.budget).then_some(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A configured bare-metal plan: realtime, pinned, nice -10.
    fn configured() -> SchedPlan {
        SchedPlan::detect(true, true, 10, -10, MemoryLock::Current)
    }

    #[test]
    fn default_plan_is_coherent() {
        let plan = SchedPlan::default();
        assert!(plan.realtime_enabled());
        assert_eq!(plan.frame_class(), FrameClass::Realtime);
        if let Some(cpu) = plan.frame_cpu() {
            assert!(plan.frame_mask.is_some());
            assert!(
                plan.rest.iter().all(|c| *c != cpu),
                "frame cpu leaks into rest"
            );
        }
        assert_eq!(plan.policy_for(ThreadRole::Frame), SchedPolicy::RoundRobin);
        assert_eq!(plan.policy_for(ThreadRole::FrameFeeder), SchedPolicy::Other);
        assert_eq!(plan.policy_for(ThreadRole::Background), SchedPolicy::Other);
    }

    /// The documented development loop is a nested session. It cannot take a
    /// realtime slot or a dedicated core from the host compositor, but it must
    /// keep the nice level — that is the only protection it has, and dropping
    /// it was exactly how a compile made a nested session unusable.
    #[test]
    fn a_nested_session_keeps_its_nice_but_drops_realtime_and_the_pin() {
        let plan = configured().without_privileged_elevation();
        assert!(!plan.realtime_enabled());
        assert_eq!(plan.frame_class(), FrameClass::Unprivileged);
        assert_eq!(plan.frame_cpu(), None, "a nested session owns no core");
        assert!(plan.pin_for(ThreadRole::Frame).is_none());
        // The protection that survives.
        assert_eq!(plan.nice_for(ThreadRole::Frame), -10);
        assert_eq!(plan.memory_lock(), MemoryLock::Current);
        // Nothing is elevated on the ordinary path either.
        assert_eq!(plan.policy_for(ThreadRole::Frame), SchedPolicy::Other);
        assert_eq!(plan.rt_priority_for(ThreadRole::Frame), 0);
    }

    /// A session with realtime turned off in configuration is a different
    /// statement from a nested one: it asked for no privileged elevation and
    /// the plan must not invent any — but the nice still applies.
    #[test]
    fn an_unprivileged_plan_still_applies_its_nice() {
        let plan = SchedPlan::detect(false, false, 10, -5, MemoryLock::Off);
        assert!(!plan.realtime_enabled());
        assert_eq!(plan.nice_for(ThreadRole::Frame), -5);
        assert_eq!(plan.policy_for(ThreadRole::Frame), SchedPolicy::Other);
        assert_eq!(plan.policy_for(ThreadRole::FrameFeeder), SchedPolicy::Other);
    }

    #[test]
    fn an_inert_plan_changes_nothing() {
        let plan = SchedPlan::inert();
        assert!(!plan.realtime_enabled());
        assert_eq!(plan.frame_cpu(), None);
        assert!(plan.pin_for(ThreadRole::Frame).is_none());
        assert!(plan.pin_for(ThreadRole::Background).is_none());
        assert_eq!(plan.policy_for(ThreadRole::Frame), SchedPolicy::Other);
        assert_eq!(plan.nice_for(ThreadRole::Frame), 0);
        assert_eq!(plan.rt_priority_for(ThreadRole::Frame), 0);
        assert_eq!(plan.memory_lock(), MemoryLock::Off);
    }

    /// Background work is demoted in *both* classes. Under realtime the frame
    /// and feeder threads hold RT slots; under the ordinary class the demotion
    /// is the only thing keeping a scan or a status probe off the frame
    /// thread's runqueue during a compile.
    #[test]
    fn background_work_is_demoted_in_both_classes() {
        for plan in [
            configured(),
            SchedPlan::detect(false, false, 10, -10, MemoryLock::Off),
        ] {
            assert_eq!(plan.nice_for(ThreadRole::Background), 10);
            assert_eq!(plan.policy_for(ThreadRole::Background), SchedPolicy::Other);
        }
    }

    #[test]
    fn rt_priority_is_bounded() {
        let plan = SchedPlan::detect(true, false, 500, -10, MemoryLock::Current);
        assert!((1..=99).contains(&plan.rt_priority())); // clamp 1..=99
        let plan2 = SchedPlan::detect(true, false, 0, -10, MemoryLock::Current);
        assert!((1..=99).contains(&plan2.rt_priority()));
    }

    #[test]
    fn feeder_stays_non_realtime_above_apps_and_below_frame() {
        let plan = configured();
        assert_eq!(plan.policy_for(ThreadRole::Frame), SchedPolicy::RoundRobin);
        assert_eq!(plan.policy_for(ThreadRole::FrameFeeder), SchedPolicy::Other);
        assert_eq!(plan.rt_priority_for(ThreadRole::FrameFeeder), 0);
        assert_eq!(plan.rt_priority_for(ThreadRole::Frame), 10);
        assert!(plan.nice_for(ThreadRole::FrameFeeder) < 0);
        assert!(plan.nice_for(ThreadRole::Frame) < plan.nice_for(ThreadRole::FrameFeeder));
    }

    #[test]
    fn watchdog_evaluates_active_stalls_without_idle_false_positives() {
        let w = DeadlineWatchdog::new(std::time::Duration::from_millis(50));
        // Under budget: no stall
        assert!(
            w.check_execution_stall(std::time::Duration::from_millis(16))
                .is_none()
        );
        // Over budget: stall reported
        assert_eq!(
            w.check_execution_stall(std::time::Duration::from_millis(80)),
            Some(std::time::Duration::from_millis(80))
        );
        // Idle (not animating): long interval does NOT trigger stall
        assert!(
            w.check_pacing_stall(false, std::time::Duration::from_millis(1000))
                .is_none()
        );
        // Active animating: long interval DOES trigger stall
        assert_eq!(
            w.check_pacing_stall(true, std::time::Duration::from_millis(120)),
            Some(std::time::Duration::from_millis(120))
        );
    }

    #[test]
    fn no_pin_leaves_frame_unpinned() {
        let plan = SchedPlan::detect(true, false, 10, -10, MemoryLock::Current);
        assert!(plan.frame_cpu().is_none());
        assert!(plan.pin_for(ThreadRole::Frame).is_none());
    }

    #[test]
    fn test_inv_arch_95_frame_cpu_avoids_the_irq_cpu() {
        // `[INV-ARCH-95]`: CPU 0 carries the legacy IRQ routes and the ACPI
        // SCI, so it is never the dedicated frame CPU unless it is the only
        // online CPU. Furthermore, a Performance Core is prioritized over LP E-cores.
        assert_ne!(preferred_frame_cpu(&[0, 1, 2, 3]), 0);
        assert_ne!(preferred_frame_cpu(&[4, 5]), 0);
        assert_eq!(
            preferred_frame_cpu(&[0]),
            0,
            "single-CPU host still needs a pin"
        );
        let plan = configured();
        if let Some(cpu) = plan.frame_cpu()
            && plan.available.as_ref().is_some_and(|cpus| cpus.len() > 1)
        {
            assert_ne!(cpu, 0, "frame loop must not share CPU 0's runqueue");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_frame_cpu_avoids_low_power_e_cores() {
        let available: Vec<usize> = (0..16).collect();
        let chosen = preferred_frame_cpu(&available);
        assert_ne!(chosen, 0, "CPU 0 must not be chosen");
        assert_ne!(chosen, 14, "LP E-core 14 must not be chosen");
        assert_ne!(chosen, 15, "LP E-core 15 must not be chosen");
        assert!(
            (1..=5).contains(&chosen),
            "expected a P-core (1..=5), got {chosen}"
        );
    }

    #[test]
    fn test_inv_arch_97_frame_mask_and_rest_partition_the_available_set() {
        let plan = configured();
        let (Some(available), Some(mask)) = (plan.available.as_ref(), plan.frame_mask.as_ref())
        else {
            // Non-Linux or a host with no discoverable affinity set.
            return;
        };
        assert_eq!(mask.len(), 1, "the frame loop owns exactly one CPU");
        let frame = mask[0];
        assert!(available.contains(&frame));
        // Every other CPU is a feeder/background CPU, and the frame CPU is in
        // neither.
        assert!(!plan.rest.contains(&frame));
        assert_eq!(plan.rest.len() + 1, available.len());
    }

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
        let plan = configured();
        let Some(available) = plan.available.clone().filter(|cpus| cpus.len() > 1) else {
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

    #[cfg(target_os = "linux")]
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
            arm_rttime_watchdog_if_realtime();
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

    #[cfg(target_os = "linux")]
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
        assert_eq!(clamped.rlim_cur, 200_000);
        assert_eq!(clamped.rlim_max, 200_000);
    }
}
