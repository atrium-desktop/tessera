---
id: ADR-0305
title: "Init-and-drop capabilities, minimal realtime scope, and full cgroup v2 MemoryLow propagation"
status: accepted
date: 2026-12-11
scope: tessera-env, tessera, tessera-shell-client, tessera-ipc, system, docs
superseded_by: null
negative_knowledge: true
---

# 0305. Init-and-Drop Capabilities, Minimal Realtime Scope, and Full cgroup v2 MemoryLow Propagation

- Status: Accepted
- Date: 2026-12-11
- Deciders: Tessera Maintainers
- Amends: [ADR-0280](0280-scheduling-privilege-is-granted-by-the-user-manager.md), [ADR-0302](0302-end-to-end-high-priority-presentation-and-slow-client-isolation.md)
- Amended by: [ADR-0306](0306-session-slice-cpu-weight-bounded-rlimits-and-lifecycle-hygiene.md) — *Session-slice CPUWeight, bounded session RLIMITs, desktop umask isolation, and clean unit teardown*: `session.slice.d/50-tessera-compositor-memory.conf` is replaced by `session.slice.d/50-tessera-compositor.conf` (`CPUWeight=1000` + `MemoryLow=256M`), `IOWeight` is removed, `LimitMEMLOCK` is bounded to `512M` alongside `LimitRTTIME=2000000`, ordinary desktop launches restore `umask 0022`, and `tessera.service` tears down `graphical-session.target` directly

---

## Context and Problem Statement

ADR-0280 and ADR-0302 established delegated CPU scheduling limits, `VK_KHR_global_priority` GPU preemption via `CAP_SYS_NICE`, and cgroup v2 session guardrails (`CPUWeight=1000`, `MemoryLow=256M`). Auditing the end-to-end privilege and resource boundary against Linux kernel semantics exposed four concrete flaws:

1. **Capabilities were retained for the entire process lifetime**: Both `/usr/bin/tessera` (including one-shot CLI invocations such as `tessera display`) and `/usr/bin/tessera-shell` kept `CAP_SYS_NICE` in their Effective and Permitted sets after Vulkan device creation and thread scheduling setup, leaving unnecessary attack surface and allowing worker threads spawned afterward to inherit the capability sets.
2. **Non-frame worker threads entered realtime scheduling**: `FrameFeeder` threads (PNG screenshot encoding and video wallpaper decoding) ran in `SCHED_RR`, needlessly placing heavy codecs inside the realtime class. Meanwhile, `Frame` requested `SCHED_FIFO` first instead of bounded `SCHED_RR`.
3. **Frame-thread elevation happened after spawning worker threads and IPC**: Moving frame-thread elevation ahead of capability drop so bare-TTY `setcap` runs also elevate CPU scheduling requires ensuring `tessera-ipc-accept` (and the connection/writer threads it spawns) never inherits realtime scheduling from the main thread.
4. **cgroup v2 `MemoryLow=256M` on `tessera.service` was silently clamped to zero**: In Linux cgroup v2, effective `memory.low` is the minimum across every ancestor (`user.slice` → `user-.slice` → `user@.service` → `session.slice` → `tessera.service`). Stock systems leave `user.slice`, `user-.slice`, `user@.service`, and `session.slice` at `0`, silently nullifying `MemoryLow=256M` on `tessera.service` in the exact same way PAM defaults once nullified `LimitRTPRIO` (ADR-0280).

---

## Decision Drivers

- **Least privilege with zero external daemons**: Use Linux's built-in file capability (`setcap cap_sys_nice+ep`) without `rtkit` or `libcap`, and permanently drop every capability before spawning worker threads, publishing sockets, or forking child processes.
- **Minimal realtime blast radius**: Only the single compositor frame thread enters bounded realtime (`SCHED_RR | SCHED_RESET_ON_FORK` with `RLIMIT_RTTIME` + `SIGXCPU` graceful demotion). Heavy codecs, IPC, and shell UI run under ordinary EEVDF (`SCHED_OTHER`) with tiered `nice` and `CPUWeight=1000`.
- **No silent cgroup clamping**: Every cgroup v2 memory-reclaim floor declared on `tessera.service` must be propagated across its entire ancestor slice chain and mechanically enforced by integration tests.

---

## Decision Outcome

### 1. Shared Init-and-Drop Capability Primitive (`tessera-env::capabilities`)
- Add `tessera_env::capabilities` using direct Linux v3 `capget(2)` / `capset(2)` syscalls and `prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL)` with zero external library dependencies.
- **`tessera` CLI subcommands (`run_session_command`)**: Drop all capabilities fail-closed immediately before logging or IPC so one-shot commands never execute with `CAP_SYS_NICE`.
- **`tessera` compositor**: Immediately after `Engine::new` creates the high-priority Vulkan device and `sched::arm_frame_thread_policy` elevates the main thread, call `tessera_env::capabilities::drop_all_and_log("compositor")?` (fail-closed if capabilities were present and `capset(2)` failed) **before** spawning any worker thread (`CaptureWorker`, `WallpaperLoader`, `tessera-ipc`, etc.), publishing the Wayland socket, or forking any child process.
- **`tessera-shell`**: Create its high-priority Vulkan device (`Graphics::new`) immediately after connecting to `WAYLAND_SOCKET` and call `tessera_env::capabilities::drop_all_and_log("shell")?` (fail-closed) **before** spawning `Link`, `Scanner`, or `tray` threads.
- After the sets are verified empty, restore `prctl(PR_SET_DUMPABLE, 1)`. Executing a file-capability binary clears the dumpable flag (`fs.suid_dumpable=0`), which makes `/proc/<pid>/exe` unreadable to every same-user process; the compositor then cannot resolve the shell's executable, refuses the executable-bound `tessera-shell` scope (ADR-0128), and the Dock and launcher receive no application catalog. With every capability gone the process holds no authority beyond its user, so the flag's reason no longer applies. `drop_all` restores it on both the dropped and already-empty paths.
- If `CapInh != 0` was observed prior to dropping (e.g., mispackaged `+eip`), log an explicit warning directing packagers to `+ep`, while still clearing `Inheritable`, `Ambient`, `Permitted`, and `Effective` to zero.

### 2. Minimal Realtime Scope and Deferred Watchdog Arming
- Restrict realtime scheduling strictly to `ThreadRole::Frame` using `SCHED_RR | SCHED_RESET_ON_FORK` (removing `SchedPolicy::Fifo`).
- Move `ThreadRole::FrameFeeder` (`CaptureWorker`, `WallpaperLoader` workers) to `SCHED_OTHER` at `nice -5` (matching `tessera-shell`'s `SUPERVISED_UI_NICE = -5`): above ordinary `nice 0` applications and `+10` background probes under EEVDF, never inside RT.
- Pass `sched::mark_session_spawner` into `tessera_ipc::Server::start_with_journal_broadcaster_and_thread_init` (backed by a default `SCHED_OTHER nice 0` demotion inside `tessera-ipc`) so neither `tessera-ipc-accept` nor its child connection/writer threads inherit `SCHED_RR` or a dedicated frame-CPU affinity pin when `pin_frame = true`.
- Install the graceful `SIGXCPU` demotion handler immediately on realtime promotion. A login session can already enforce `RLIMIT_RTTIME` during startup. Bound the limits at `run_loop` entry after dropping capabilities.
- Keep application discovery and icon decoding on the background scanner from the first request. Start with embedded icons, wake the loop when results arrive and upload bounded slices even on an idle desktop. A synchronous theme lookup during startup exhausted an inherited 500 ms realtime budget on a physical VT before the old handler was installed.

### 3. Complete cgroup v2 `MemoryLow=256M` Ancestor Chain
- Propagate `MemoryLow=256M` through every ancestor in the cgroup v2 tree:
  - `system/lib/systemd/system/user.slice.d/50-tessera-compositor-memory.conf`
  - `system/lib/systemd/system/user-.slice.d/50-tessera-compositor-memory.conf`
  - `system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf`
  - `system/lib/systemd/user/session.slice.d/50-tessera-compositor-memory.conf`
  - `system/lib/systemd/user/tessera.service`
- Keep `mlockall(MCL_CURRENT)` (without `MCL_FUTURE`, per ADR-0285) as defense-in-depth for systems that run outside systemd or omit slice drop-ins.
- Verify the live cgroup v2 `memory.low` ancestor chain once at startup in `delegation.rs` whenever the leaf unit requests `memory.low > 0`, naming any clamping ancestor(s) and the exact drop-in remediation so missing slice drop-ins never degrade silently.
- Mechanically enforce the full five-file `MemoryLow=256M` chain and forbid `AmbientCapabilities=` on `tessera.service` and `user@.service.d` in `tests/integration/scheduling_delegation.rs` (`[INV-ARCH-174]`).

---

## Rejected Alternatives & Negative Knowledge

### `AmbientCapabilities=CAP_SYS_NICE` on `tessera.service` or `user@.service`
- **Why considered**: Injecting capabilities via systemd unit files looks cleaner than `setcap` on the installed binary.
- **Why rejected**: `systemd --user` runs unprivileged with empty capability sets, so `AmbientCapabilities=CAP_SYS_NICE` on `tessera.service` fails with `EPERM` (`218/CAPABILITIES`). Placing `AmbientCapabilities=CAP_SYS_NICE` on system-level `user@.service` is worse: it leaks `CAP_SYS_NICE` into every user process (browsers, terminals, Flatpak, Steam) and breaks sandboxed runtimes such as `bwrap` (`Unexpected capabilities`). Narrow file capabilities (`setcap cap_sys_nice+ep`, never `+eip`) plus immediate post-init `capset(2)` drop strictly contain privilege to the initialization window of `/usr/bin/tessera` and `/usr/bin/tessera-shell`.

### Keeping `CAP_SYS_NICE` in `Permitted` for In-Place Vulkan Device Recovery
- **Why considered**: Retaining `CAP_SYS_NICE` in `CapPrm` (with `CapEff=0`) would allow re-raising it briefly if a `VkDevice` were ever recreated after `VK_ERROR_DEVICE_LOST`.
- **Why rejected**: Neither `tessera` nor `tessera-shell` recreates its `optics_gfx::Device` in place (`Restart=on-failure` on `tessera.service` and shell-generation supervision handle fatal device loss). Zeroing both `CapEff` and `CapPrm` eliminates residual capability state completely with simpler code.

### Replacing `mlockall(MCL_CURRENT)` Entirely with `MemoryLow`
- **Why considered**: `MemoryLow` provides softer, elastic reclaim protection than memory locking.
- **Why rejected**: Bare-TTY sessions and distributions that omit system slice drop-ins receive no `MemoryLow` protection. Because ADR-0285 already dropped `MCL_FUTURE`, `mlockall(MCL_CURRENT)` locks only the small startup resident working set and never locks subsequent client textures, complementing `MemoryLow=256M` without OOM risk.

---

## Consequences

### Positive
- Running `/usr/bin/tessera` and `/usr/bin/tessera-shell` processes hold `CapEff=0, CapPrm=0, CapInh=0` for their entire active session, while retaining full hardware GPU preemption (`REALTIME`/`HIGH` Vulkan queue) and bounded CPU realtime on both systemd and bare-TTY sessions.
- Only one thread in the entire session (`Frame`) enters realtime (`SCHED_RR`), eliminating RT contention from codecs, capture encoders, and IPC workers.
- `MemoryLow=256M` is actually honoured by the Linux kernel instead of silently clamped to zero.

### Negative / Trade-offs
- Installed binaries with `setcap cap_sys_nice+ep` execute with `AT_SECURE=1`, so glibc ignores `LD_LIBRARY_PATH`/`LD_PRELOAD` and the Vulkan loader ignores `VK_ICD_FILENAMES`/`VK_LAYER_PATH`. Packaging with `OPTICS_DYNAMIC=1` must install shared libraries into standard `ldconfig` search paths, and development binaries under `target/` should remain un-capped so debugging layers continue to work.
- Both processes become ptrace-able by same-user processes (subject to Yama `ptrace_scope`) once initialization ends, exactly like every other process the user runs. Keeping them non-dumpable would break the kernel-verified executable binding that built-in IPC scopes depend on.
- Three additional vendor drop-ins ship in `system/` to keep the cgroup v2 `MemoryLow` ancestor chain unbroken.
