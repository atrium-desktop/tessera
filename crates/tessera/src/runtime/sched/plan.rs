//! Scheduling policy and per-role resource assignments.
use super::topology::{detect_online_cpus, preferred_frame_cpu};

/// Which part of the compositor a thread serves. Priority is staged so the
/// frame loop always wins the runqueue, its feeders come second, and
/// background work is pushed to the leftover cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadRole {
    /// The compositor's single event/render/present loop. Highest priority;
    /// optionally pinned to a dedicated CPU.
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
/// `frame_class` and `frame_cpu` are independent: a session can ask for the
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
            available: None,
            rt_priority: 0,
            frame_nice: 0,
            rest: Vec::new(),
            memory_lock: MemoryLock::Off,
        }
    }

    pub(super) fn available_cpus(&self) -> Option<&[usize]> {
        self.available.as_deref()
    }

    /// Build a plan from the host's online CPU topology.
    ///
    /// - `realtime` selects [`FrameClass::Realtime`] (with the privilege
    ///   fallbacks in `threads::apply_role`) instead of [`FrameClass::Unprivileged`].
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
        let frame_cpu = available
            .as_deref()
            .filter(|_| pin)
            .map(preferred_frame_cpu);
        let rest = match (&available, frame_cpu) {
            (Some(cpus), Some(frame)) => cpus.iter().copied().filter(|&cpu| cpu != frame).collect(),
            _ => Vec::new(),
        };
        Self {
            frame_class: if realtime {
                FrameClass::Realtime
            } else {
                FrameClass::Unprivileged
            },
            frame_cpu,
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
        self.rest.clear();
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
    #[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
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
        let Some(available) = self.available.as_deref() else {
            return self;
        };
        if !available.contains(&cpu) {
            // The requested CPU is not in the affinity set (offline or
            // cpuset-forbidden); keep the auto-detected pin rather than
            // pinning to a forbidden core.
            return self;
        }
        self.frame_cpu = Some(cpu);
        self.rest = available.iter().copied().filter(|&c| c != cpu).collect();
        self
    }

    /// Borrow the startup mask. On a single CPU the workers must share it.
    pub(super) fn pin_for(&self, role: ThreadRole) -> Option<&[usize]> {
        match role {
            ThreadRole::Frame => self.frame_cpu.as_ref().map(std::slice::from_ref),
            ThreadRole::FrameFeeder | ThreadRole::Background if self.rest.is_empty() => {
                self.available_cpus()
            }
            _ => Some(&self.rest),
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
            assert!(plan.pin_for(ThreadRole::Frame).is_some());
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
    fn pin_override_and_nested_reset_update_both_masks() {
        let plan = SchedPlan {
            available: Some(vec![1, 2, 3]),
            ..SchedPlan::inert()
        }
        .with_frame_pin(2)
        .with_frame_pin(99);
        assert_eq!(plan.pin_for(ThreadRole::Frame), Some([2].as_slice()));
        assert_eq!(
            plan.pin_for(ThreadRole::FrameFeeder),
            Some([1, 3].as_slice())
        );
        let nested = plan.without_privileged_elevation();
        assert_eq!(nested.pin_for(ThreadRole::Frame), None);
        assert_eq!(
            nested.pin_for(ThreadRole::Background),
            Some([1, 2, 3].as_slice())
        );
    }

    #[test]
    fn test_inv_arch_97_frame_mask_and_rest_partition_the_available_set() {
        let plan = configured();
        let (Some(available), Some(mask)) =
            (plan.available.as_ref(), plan.pin_for(ThreadRole::Frame))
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
}
