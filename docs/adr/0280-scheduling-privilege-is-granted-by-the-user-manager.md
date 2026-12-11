---
- Amended by: [ADR-0285](0285-scheduling-protection-is-layered-not-switched.md) — *Scheduling Protection Is Layered, Not Switched*: the diagnosis reports only the limits the resolved plan needs
id: ADR-0280
title: "Scheduling privilege is granted by the user manager and verified at startup"
status: accepted
date: 2026-12-04
scope: compositor, scheduling, systemd, packaging, docs
superseded_by: null
negative_knowledge: true
---

# 0280. Scheduling Privilege Is Granted by the User Manager and Verified at Startup

- Status: Accepted
- Date: 2026-12-04
- Deciders: Tessera Maintainers
- Amends: [ADR-0199](0199-realtime-compositor-scheduling.md)

- Amended by: [ADR-0302](0302-end-to-end-high-priority-presentation-and-slow-client-isolation.md) — *End-to-end high-priority presentation and slow-client isolation*: `RLIMIT_RTTIME` bounds the realtime frame thread, and `CAP_SYS_NICE` is diagnosed for GPU queue priority
- Amended by: [ADR-0305](0305-init-and-drop-capabilities-minimal-realtime-and-cgroup-memory-chain.md) — *Init-and-drop capabilities, minimal realtime scope, and full cgroup v2 MemoryLow propagation*: capabilities are permanently dropped after init, realtime is restricted to `SCHED_RR` on the frame thread, and `MemoryLow=256M` propagates across the full ancestor chain
- Amended by: [ADR-0306](0306-session-slice-cpu-weight-bounded-rlimits-and-lifecycle-hygiene.md) — *Session-slice CPUWeight, bounded session RLIMITs, desktop umask isolation, and clean unit teardown*: `LimitMEMLOCK` is bounded to `512M` for `MCL_CURRENT`, `LimitRTTIME=2000000` caps session-wide RT spins, `CPUWeight=1000` is paired on `session.slice`, and decorative `IOWeight` is removed
---

## Context and Problem Statement

ADR-0199 decided that Tessera owns its frame-loop schedule and delegated the
privileges it needs in the shipped unit:

```ini
LimitRTPRIO=50
LimitNICE=-15
LimitMEMLOCK=infinity
```

Seven consecutive boots of a real session showed every one of those grants
clamped to nothing:

```console
$ systemctl --user show tessera.service -p LimitRTPRIO -p LimitNICE -p LimitMEMLOCK
LimitRTPRIO=50
LimitNICE=35                  # systemd's unsigned encoding of nice -15
LimitMEMLOCK=infinity

$ grep -E 'nice|locked|realtime' /proc/$(pgrep -x tessera)/limits
Max locked memory         8388608              8388608              bytes
Max nice priority         0                    0
Max realtime priority     0                    0
```

The unit's request never reached the process. A process cannot raise a resource
limit above its parent's hard limit, and the parent of every user unit is the
systemd **user manager** (`user@UID.service`), which logind starts with the PAM
defaults `RLIMIT_RTPRIO=0`, `RLIMIT_NICE=0`, `RLIMIT_MEMLOCK=8 MiB`. The
delegation was declared one level too low, where `systemd` can only honour it if
the level above already allows it.

The failure mode this produced is exactly the one ADR-0199 exists to prevent,
and it was invisible:

- the frame thread ran `SCHED_OTHER`, nice `0` (no thread in the process was
  `FF`/`RR`);
- `mlockall` failed with `ENOMEM` and `setpriority(-10)` with `EPERM` on every
  start;
- the only trace was two per-syscall warnings whose advice — "run under
  tessera.service" — was wrong, because the process already was;
- under a compile storm the desktop stalled for 1.2 s–3.6 s per frame, and the
  kernel logged 904 `Atomic update failure on pipe A` errors in a six-day
  session.

An operator reading those two lines had no way to learn that the fix is a file
in `/usr/lib/systemd/system/`, not a change to the compositor's own unit.

## Decision Drivers

- ADR-0199's promise ("the frame loop survives a compile storm") must be true on
  a stock install, not only on a machine whose administrator guessed the
  delegation level.
- Silent degradation of a latency-critical path is the worst possible failure
  mode: the desktop freezes and every individual subsystem looks healthy.
- The compositor must still start unprivileged (nested development, bare TTYs,
  containers without any of these limits).
- No broad ambient authority: no `CAP_SYS_NICE` on the binary, no setuid helper,
  no re-exec through `systemd-run`.

## Considered Options

- **Grant at the source: a system drop-in for `user@.service`.** One shipped
  file, one `daemon-reload`, standard practice (KWin and sway delegate the same
  way through PAM or the user manager).
- **Keep the grant on `tessera.service` only.** Status quo; provably clamped.
- **Rely on rtkit for `SCHED_RR` and give up `mlockall`/nice.** rtkit grants a
  bounded realtime slice through D-Bus; it cannot express negative nice or
  memory locking, and it adds a service dependency to the frame path's startup.
- **Re-exec the compositor under a privileged manager.** Breaks the session
  cgroup (Interaction Domains are delegated from it) and adds a failure mode
  exactly where a failure costs the whole desktop.
- **Detect failure and retry/log per syscall.** What shipped; produces advice
  that cannot be acted on.

## Decision Outcome

Chosen option: "Grant at the source", plus a startup verification so the state
is observable rather than inferred.

### 1. The grant ships as a user-manager drop-in

`system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf`
sets `LimitRTPRIO=50`, `LimitNICE=-15`, and `LimitMEMLOCK=infinity` on the user
manager itself, so every session it starts inherits a ceiling high enough for
the compositor to raise its own frame thread. It installs to
`/usr/lib/systemd/system/user@.service.d/` (vendor location, `0644`), belongs to
the core package, and is listed in the
[install manifest](../how-to/build-and-run.md#install-manifest).

`tessera.service` keeps its three `Limit*` lines: they are the request the code
in `crates/tessera/src/runtime/sched/` is written against, and they document the
contract where a reader looks for it. They are no longer the grant.

### 2. The compositor verifies the effective limits, once

`sched::verify_delegation` reads `RLIMIT_RTPRIO`, `RLIMIT_NICE`, and
`RLIMIT_MEMLOCK` with `getrlimit` before any worker thread exists, compares them
with the armed plan (`rt_priority`, `frame_nice`), and logs **one** line naming
the missing limits, the drop-in to install, and the reload that activates it.
`RLIMIT_NICE` is compared in its encoded form (`20 - nice`), and only when the
plan asks for a negative nice.

Per-syscall rejections (`sched_setscheduler`, `setpriority`, `mlockall`) drop to
`debug`: they repeat per thread and cannot name a remediation the startup report
has not already named. The compositor still starts and still pins CPUs; the plan
degrades exactly as ADR-0199 promised, but it now says why.

The verification is silent when the plan is disabled (`realtime = false`, or a
nested session), because there is nothing to grant.

## Invariants & Behavioral Boundaries

- `[INV-ARCH-174] Delegation is declared where it takes effect and verified
  where it is used.` A limit the compositor depends on must appear both in the
  user-manager drop-in (where the kernel honours it) and in the compositor's own
  unit (where the code reads it), and the two files must agree. Mechanically
  enforced by `tests/integration/scheduling_delegation.rs`
  (`test_inv_arch_174_*`), which fails when either file loses or changes a
  limit, when the drop-in moves out of the vendor system-unit path, or when the
  unit stops pointing at it. The wording of the runtime diagnostic is pinned by
  the unit tests in `crates/tessera/src/runtime/sched/delegation.rs`.

## Rejected Alternatives & Negative Knowledge

### Keeping the grant on `tessera.service` only
- **Why considered**: it is the obvious place, and it is what ADR-0199
  originally shipped.
- **Why rejected**: `RLIMIT_*` is inherited downward from a hard limit that only
  a privileged ancestor may raise. A user unit's request is silently clamped to
  the user manager's PAM defaults, with no error and no warning anywhere. Two
  field sessions proved the clamp is total (`0 / 0 / 8 MiB`), not partial.

### rtkit or `CAP_SYS_NICE` on the binary
- **Why considered**: both give realtime without touching systemd units.
- **Why rejected**: rtkit cannot express negative nice or memory locking, and a
  file capability is ambient authority on the desktop binary for a privilege
  needed by one thread of one process.

### Treating the per-syscall warning as the diagnostic
- **Why considered**: it was already implemented and needs no new code path.
- **Why rejected**: it fires per thread, after the fact, and its advice
  ("run under tessera.service") is wrong for the only case that occurred. A
  diagnostic that cannot be acted on is worse than none: it trains operators to
  ignore the line.

## Consequences

### Positive

- A stock install gets the frame-loop priority ADR-0199 promised, so the
  compile-storm and swap-pressure stalls that motivated this record stop
  happening.
- When the grant is missing, one log line names the file and the command, instead
  of two lines of wrong advice per thread per start.
- The packaging contract is explicit: dropping the drop-in is a documented
  regression, not an undocumented assumption.

### Negative / Trade-offs

- The fix requires writing below `/usr/lib/systemd/`, i.e. root, and takes
  effect for sessions started after `systemctl daemon-reload`. An existing
  session keeps its inherited limits until the user logs in again; the startup
  report makes that state visible instead of mysterious.
- A distribution that ships the compositor but drops the drop-in stays correct
  and startable, but runs unprivileged and now says so on every start. That is
  the intended failure mode.
- `systemctl show` reports the unit's request, not the kernel's answer, so
  operators must read `/proc/<pid>/limits`. The packaging validation section
  shows the command.
