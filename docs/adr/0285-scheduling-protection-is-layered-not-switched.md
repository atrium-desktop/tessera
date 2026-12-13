---
id: ADR-0285
title: "Scheduling protection is layered, not switched: priority applies in every class, and the pin is opt-in"
status: accepted
date: 2026-12-06
scope: tessera, tessera-config, docs/reference
superseded_by: null
negative_knowledge: true
---

# 0285. Scheduling Protection Is Layered, Not Switched

- Status: Accepted
- Date: 2026-12-06
- Deciders: Tessera Maintainers
- Amends: [ADR-0199](0199-realtime-compositor-scheduling.md), [ADR-0280](0280-scheduling-privilege-is-granted-by-the-user-manager.md)
- Related: [ADR-0204](0204-frame-scheduling-reserves-a-runqueue-the-desktop-does-not-use.md), [ADR-0210](0210-performance-core-affinity-allocation-zero-copy-strided-uploads-and-quiescent-lens-lifecycle.md)
- Amended by: [ADR-0289](0289-frame-loop-lock-freedom-quiescent-chrome-and-underlay-fallthrough.md) — *Frame-loop lock freedom, quiescent chrome retention, and single-surface underlay fallthrough*

- Amended by: [ADR-0302](0302-end-to-end-high-priority-presentation-and-slow-client-isolation.md) — *End-to-end high-priority presentation and slow-client isolation*: a `SIGXCPU` watchdog demotes a runaway realtime frame thread
---

## Context and Problem Statement

A `cargo build` made the whole desktop unusable, and the protection that was
supposed to prevent it was absent in the two configurations developers actually
run:

1. **A nested session disabled the whole layer.** `plan_from_config` returned
   `SchedPlan::disabled()` when `nested` was true, and the development loop
   (`scripts/run-nested-session.sh`) is nested by definition. The frame thread then
   ran at `nice 0`, at parity with every compile worker, on a shared runqueue.
2. **A DRM session without the delegated limits degraded silently.** `verify_delegation`
   warned once at startup when the user-manager drop-in was missing, but the
   per-syscall failures dropped to `debug`. The session looked configured and
   behaviour was unchanged.
3. **The plan pinned the frame loop to one CPU by default.** The frame loop is
   one serial thread whose frame is a burst of CPU work — scene observation,
   occlusion walk, layout, draw encoding. A one-CPU affinity mask removes the
   scheduler's ability to give that burst a second core, so the pin could only
   help if the burst provably fit one core, which was never measured.
4. **`mlockall(MCL_CURRENT | MCL_FUTURE)` was unconditional.** Locking every
   future page makes the compositor's own growth unreclaimable — during exactly
   the memory pressure a compile creates, which inverts the intent.

The layer modelled four independent questions as one `enabled` flag: *may I take
a realtime slot?*, *may I take a CPU?*, *what nice should I run at?*, and *how
much memory may I lock?*. Only the first two need privilege, so one flag could
only ever be right for the privileged case.

## Decision

**The four questions are four values, and every one that needs no privilege is
always applied.**

1. **`FrameClass`** — `Realtime` (privileged) or `Unprivileged`. Realtime falls
   back `SCHED_FIFO` → `SCHED_RR` → `SCHED_OTHER` as the kernel refuses.
2. **`frame_mask`** — the pin, independent of the class.
3. **`frame_nice`** — applied in **both** classes. This is the protection that
   survives without any grant, and it is what keeps an unprivileged session
   responsive during a compile.
4. **`MemoryLock`** — `Current` (default), `All`, or `Off`, as configuration.

`SchedPlan::without_privileged_elevation()` is what a nested session resolves
to: no realtime class, no pin, **nice kept**. A nested session must not take
either privileged resource from the compositor that is compositing it; it can
still ask the kernel for a lower nice, and that is the whole difference between
a usable nested session and an unusable one.

`pin_frame` defaults to **false**. Priority applies on whichever core the loop
runs on; affinity only helps when the loop's worst case is known to fit one
core. Enable it when that has been measured.

`memory_lock` defaults to **current**. The frame path's hot set is resident at
startup; locking every future page turns the compositor's normal growth into an
unreclaimable commitment.

`delegation::diagnosis` takes the plan and reports **only the limits that plan
needs**. A nested session that requests nothing privileged is silent — telling a
development session to install a system-level drop-in for a privilege it never
asked for is how operators learn to ignore the warning.

## Consequences

### Positive
- A nested session and an unprivileged DRM session both get the only protection
  available to them, instead of none.
- The pin, the realtime class, and the memory lock can be reasoned about and
  configured separately.
- The startup diagnosis names exactly what is missing for *this* session.

### Negative / Trade-offs
- Realtime scheduling is no longer implied by "scheduling is on": a session can
  be unprivileged and still configured. The log line states the resolved plan
  (`realtime scheduling {enabled|disabled} (frame_pin=…, rt_priority=…,
  fallback_nice=…)`) so the two are distinguishable.
- Defaulting `pin_frame` off leaves jitter to the scheduler on a machine where
  pinning would have helped. That is the safer default: a wrong pin is a hard
  ceiling, a wrong absence is a soft one.
