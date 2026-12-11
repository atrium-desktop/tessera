---
id: ADR-0306
title: "Session-slice CPUWeight, bounded session RLIMITs, desktop umask isolation, and clean unit teardown"
status: accepted
date: 2026-12-11
scope: tessera, tessera-launch-services, system, tests, docs
superseded_by: null
negative_knowledge: true
---

# 0306. Session-Slice CPUWeight, Bounded Session RLIMITs, Desktop Umask Isolation, and Clean Unit Teardown

- Status: Accepted
- Date: 2026-12-11
- Deciders: Tessera Maintainers
- Amends: [ADR-0280](0280-scheduling-privilege-is-granted-by-the-user-manager.md), [ADR-0305](0305-init-and-drop-capabilities-minimal-realtime-and-cgroup-memory-chain.md)

---

## Context and Problem Statement

Auditing the shipped systemd units, drop-ins, and application launch path against live Linux cgroup v2 and systemd semantics exposed five concrete gaps:

1. **`CPUWeight=1000` on `tessera.service` did not give a 10:1 share against `app.slice`**: In Linux cgroup v2, `cpu.weight` arbitrates strictly among siblings of the same parent cgroup. `tessera.service` sits under `session.slice`, whose sibling is `app.slice`. Because `session.slice` remained at default `cpu.weight=100`, `tessera.service`'s `CPUWeight=1000` only prioritized it against other daemons inside `session.slice` (`dbus-broker`, `pipewire`), while `session.slice` vs `app.slice` remained 1:1 under compile storms.
2. **`IOWeight=1000` on `tessera.service` was a silent no-op**: Upstream `user@.service` delegates `cpu memory pids` only (`DelegateControllers=cpu memory pids`), never `io`. No `io.weight` control file exists under `session.slice` or `tessera.service`, and modern NVMe drives default to scheduler `none`. Keeping a decorative directive violates `[INV-ARCH-174]`.
3. **Unbounded `LimitMEMLOCK=infinity` and missing `LimitRTTIME=` on `user@.service.d`**: Raising `RLIMIT_RTPRIO=50` and `RLIMIT_MEMLOCK=infinity` on `user@.service` exposed arbitrary RAM locking (local OOM DoS) and unbounded realtime CPU spin (soft lockup) to every unprivileged process in the user session. Live measurement shows `tessera`'s startup `mlockall(MCL_CURRENT)` locks ~110 MiB (`VmLck`).
4. **`UMask=0077` leaked into ordinary desktop applications**: `tessera.service` sets `UMask=0077` to protect compositor sockets, audit files, supervised daemons, and Interaction Domain sandboxes. However, ordinary desktop launches use `systemd-run --user --scope` (or `setsid --fork`), which inherit the calling process's `umask` rather than `systemd --user`'s default `0022`, causing terminals, editors, and browsers launched from the shell to create `0600`/`0700` files unexpectedly.
5. **Direct `systemctl --user start tessera.service` left `graphical-session.target` active on exit**: Without `tessera-session`, a clean `tessera quit` (exit 0) or `systemctl --user stop tessera.service` did not tear down `graphical-session.target`, leaving `xdg-desktop-portal` and other `PartOf=graphical-session.target` units lingering.

---

## Decision Drivers

- **Zero silent no-ops**: Every resource directive declared in `system/lib/systemd/` must be honored by Linux cgroup v2 and mechanically verified by startup diagnostics and integration tests (`[INV-ARCH-174]`).
- **Least privilege across the whole user session**: Bound `RLIMIT_MEMLOCK` and `RLIMIT_RTTIME` at `user@.service` so normal desktop apps cannot trigger unbounded RAM lock or infinite RT CPU spins.
- **Clean break, no compatibility clutter**: Replace `session.slice.d/50-tessera-compositor-memory.conf` cleanly with `session.slice.d/50-tessera-compositor.conf`, remove decorative `IOWeight=1000`, and isolate compositor `UMask=0077` from ordinary desktop apps in `pre_exec`.

---

## Decision Outcome

### 1. Pair `CPUWeight=1000` on `session.slice` and `tessera.service`, and remove `IOWeight=1000`
- Replace `system/lib/systemd/user/session.slice.d/50-tessera-compositor-memory.conf` with `system/lib/systemd/user/session.slice.d/50-tessera-compositor.conf`, declaring both `CPUWeight=1000` and `MemoryLow=256M`.
- Remove `IOWeight=1000` from `system/lib/systemd/user/tessera.service` and assert its absence in `tests/integration/scheduling_delegation.rs`.
- Extend `crates/tessera/src/runtime/sched/delegation.rs` to verify at startup that whenever the leaf unit requests `cpu.weight > 100`, its parent `.slice` matches it rather than remaining at default `100`.

### 2. Bound `LimitMEMLOCK=512M` and enforce session-wide `LimitRTTIME=2000000`
- Change `LimitMEMLOCK=infinity` to `LimitMEMLOCK=512M` (~4.7x observed ~110 MiB startup `MCL_CURRENT` working set) and add `LimitRTTIME=2000000` (2 s hard ceiling) in both `system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf` and `system/lib/systemd/user/tessera.service`.
- `tessera` continues tightening its own frame thread to 500 ms soft / 1000 ms hard with `SIGXCPU` graceful demotion at `run_loop` entry.
- Update `delegation.rs` so `MemoryLock::Current` accepts `RLIMIT_MEMLOCK >= 512 MiB` (while `MemoryLock::All` continues to require `unlimited`), and diagnose both an unbounded `RLIMIT_RTTIME` when realtime is granted to the user session and an overly tight `RLIMIT_RTTIME` below the 500 ms frame watchdog budget.

### 3. Restore POSIX `umask 0022` for ordinary desktop launches only
- Keep `UMask=0077` on `tessera.service` so compositor state, supervised session daemons, and `launch_managed` Interaction Domain sandboxes retain strict owner-only defaults.
- In `crates/tessera-launch-services/src/launcher.rs`, call `libc::umask(0o022)` (async-signal-safe) inside `pre_exec` of `build_ordinary_launch_command` (`prepare_ordinary_child`) right alongside CPU affinity and scheduling reset, without mutating the compositor's own process-wide `umask`.

### 4. Declarative `graphical-session.target` teardown and environment cleanup on `tessera.service`
- Add `PropagatesStopTo=graphical-session.target`, `OnSuccess=tessera-shutdown.target`, `OnFailure=tessera-shutdown.target`, and `ExecStopPost=-/usr/bin/systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY XDG_SESSION_TYPE XDG_CURRENT_DESKTOP` to `system/lib/systemd/user/tessera.service`.
- Stopping `tessera.service`, exiting cleanly via `tessera quit`, or exhausting `Restart=on-failure` now tears down `graphical-session.target` and clears exported session variables even when started directly without `tessera-session`, while `tessera-session` remains the recommended login wrapper for importing the login shell environment into `systemd --user` and D-Bus.

---

## Rejected Alternatives & Negative Knowledge

### Forcing `Delegate=io` on `user@.service.d` to salvage `IOWeight=1000`
- **Why considered**: Delegating `io` would expose `io.weight` to `session.slice` and `tessera.service`.
- **Why rejected**: Modern NVMe drives default to scheduler `none` where `io.weight` is ignored unless `blk-iocost` is explicitly enabled and calibrated per device, and Tessera's frame loop performs no blocking disk I/O during frame presentation (its resident set is already guarded by `MemoryLow=256M` + `mlockall(MCL_CURRENT)`).

### Removing `UMask=0077` from `tessera.service`
- **Why considered**: Letting `tessera.service` inherit default `0022` would avoid resetting `umask` in the launcher.
- **Why rejected**: `UMask=0077` provides defense-in-depth for compositor sockets, audit store files, supervised daemons, and Interaction Domain sandboxes. Restoring `0022` strictly inside `pre_exec` of ordinary user application launches preserves both compositor hardening and normal desktop file permissions.

---

## Consequences

### Positive
- `session.slice` genuinely receives a 10:1 CPU weight over `app.slice` under compile storms, verified both statically (`[INV-ARCH-174]`) and dynamically at startup (`delegation.rs`).
- No decorative or silently ignored systemd resource directives remain.
- Arbitrary user applications can no longer lock unlimited RAM or run unbounded realtime spin loops.
- Desktop applications launched from Tessera create files with standard `0022` permissions while compositor internals and sandboxes keep `0077`.
- Direct `systemctl --user start tessera.service` runs tear down `graphical-session.target` cleanly on exit.

### Negative / Trade-offs
- Existing installations upgrading from ADR-0305 must remove the superseded `/usr/lib/systemd/user/session.slice.d/50-tessera-compositor-memory.conf` when installing `/usr/lib/systemd/user/session.slice.d/50-tessera-compositor.conf` (handled automatically by distribution packages).
- Users who explicitly opt into `scheduling.memory_lock = "all"` (`MCL_FUTURE`) must supply an administrator override raising `LimitMEMLOCK=infinity`, which `delegation.rs` diagnoses explicitly.
