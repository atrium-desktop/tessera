---
id: ADR-0329
title: "Native Flight Recorder and Intent-First Live Diagnostics"
status: accepted
date: 2026-12-18
scope: [core/observability, core/ipc, cli/control]
superseded_by: null
negative_knowledge: true
---

# 0329. Native Flight Recorder and Intent-First Live Diagnostics

- Status: Accepted
- Date: 2026-12-18
- Deciders: Tessera maintainers
- Consulted: Runtime, DRM/KMS, IPC, CLI
- Informed: All first-party crates
- Note: A frozen snapshot ends at the effective lease deadline. Retrieval during the grace window does not add recording time.

---

## Context and Problem Statement

Tessera previously had two observability extremes with a wide operational gap
between them:

1. **Always-on frame telemetry (`tessera system frame-stats`)**: zero-allocation,
   zero-I/O rolling counters (ADR-0292). Ideal for coarse health checks, but
   blind to sub-millisecond retry spin storms (e.g. a `SCHED_RR` frame thread
   spinning 24,000 times on `i915` post-flip `EBUSY` still reported `max_us < 1 ms`
   and `stalls: 0`).
2. **Restart-only `RUST_LOG=...=trace` + `TESSERA_LOG_FORMAT=json`**: rich
   per-frame correlation (`tessera::app_frame`, `tessera::scanout`,
   `tessera::pacing`), but requires editing systemd drop-ins, restarting the
   entire graphical session, formatting hundreds of thousands of JSON lines on
   the realtime frame thread, and manually correlating logs after the fact.

Operators and automated harnesses need a **framework-level, native** diagnostic
substrate that incurs **zero overhead when disabled**, can be armed **live
without restarting the compositor**, captures **multi-facet binary events**
without blocking the `SCHED_RR` frame thread, expires fail-closed, and exposes
**intent-first human commands** (`tessera doctor`, `tessera diagnose`) instead
of forcing users to memorize internal subsystem flags.

## Decision Drivers

- **Zero cost when off**: Disabled instrumentation must compile to a single
  relaxed atomic bitmask test (`ACTIVE_MASK.load(Relaxed) & facet != 0`), with
  zero clock reads, zero allocations, and zero locks.
- **Realtime safety when on**: The `SCHED_RR` frame thread must never perform
  heap allocation, string formatting, or blocking I/O while recording. Events
  are fixed-size `Copy` structs written into a pre-allocated bounded ring buffer
  via non-blocking `try_lock`, counting drops rather than blocking.
- **Framework-level leaf crate**: Every crate (`tessera-composite`,
  `tessera-wayland`, `tessera-platform`, `tessera-protocol`, `tessera`,
  `tessera-control`) shares one native event schema and analyzer library
  (`tessera-telemetry`) without introducing dependency cycles.
- **Fail-closed leases**: Live recording is always bound to a server-capped
  monotonic lease deadline (`<= 60 s`). If the CLI crashes or is killed, the
  compositor automatically disarms and frees the ring buffer on expiry.
- **Intent-first UX with progressive disclosure**: Humans run `tessera doctor`
  (instant session check) or `tessera diagnose [stutter|direct-scanout|pacing|full]`
  (automatic capture + native Rust root-cause diagnosis). Power users and
  harnesses can opt into `--duration`, `--facets`, `--out`, and `--json`.

## Considered Options

- **Option 1: Dedicated `tessera-telemetry` leaf crate + scoped IPC lease + native analyzers + `doctor`/`diagnose` CLI**
- **Option 2: Dynamic `tracing_subscriber::reload` only (reusing text/JSON stderr logs)**
- **Option 3: External eBPF / `perf` wrapper scripts**

## Decision Outcome

Chosen option: **Option 1**, because it provides true zero-allocation binary
recording on the `SCHED_RR` frame thread, cross-crate strongly-typed event
correlation, fail-closed live leases without session restarts, and native Rust
analyzers that turn raw events into immediate human-readable root causes.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-184] Zero-Overhead Flight Recorder Gate`: Every hot-path probe must
  gate behind `tessera_telemetry::is_enabled(facet)` before reading clocks or
  computing payloads. When no lease is active, the recorder holds no ring buffer
  allocation and performs zero locks or I/O.
- `[INV-ARCH-185] Non-Blocking Realtime Recording`: Recording an event from the
  frame thread must never allocate, format strings, or block on a mutex or file
  descriptor; lock contention drops the event and increments `dropped_events`.
- `[INV-ARCH-186] Fail-Closed Diagnostic Leases`: Every live recording session
  has a server-enforced maximum duration (`MAX_LEASE_DURATION_MS = 60_000`). The
  frame loop disarms probes immediately at lease expiry and reaps the frozen
  ring buffer automatically after a short read grace window so a crashed client
  can never leave recording armed or retain memory indefinitely.
- `[INV-ARCH-187] Always-On Retry Visibility`: `FrameStatsSnapshot` always
  tracks cumulative `retry_frames` and `max_retry_streak` alongside frame
  timings so retry storms are never invisible to `tessera doctor` or
  `tessera system frame-stats`.

## Rejected Alternatives & Negative Knowledge

### Option 2: Dynamic `tracing_subscriber::reload` only
- **Why considered**: Minimal new code; reuses existing `tracing::trace!` calls.
- **Why rejected**: Formatting JSON and writing to `stderr`/journald runs
  synchronously on the `SCHED_RR` frame thread, introducing Heisenberg latency
  under high event rates (observed >400k lines in 12 s during an `EBUSY` storm),
  and produces unstructured text that forces brittle regex parsers instead of
  native typed analyzers.

### Option 3: External eBPF / `perf` wrapper scripts
- **Why considered**: Zero compositor code changes.
- **Why rejected**: Requires elevated privileges (`CAP_BPF`/`CAP_PERFMON`),
  cannot see compositor-internal Wayland/scheduler state machines without
  brittle symbol offsets, and breaks unprivileged workstation workflows.

## Consequences

### Positive
- Operators can diagnose intermittent fullscreen/direct-scanout/pacing stalls on
  a live desktop with a single command (`tessera diagnose`) and zero restarts.
- Always-on `tessera doctor` and `tessera system frame-stats` expose retry
  storms immediately.
- Native Rust analyzers eliminate ad-hoc Python regex log parsing for common
  stutter classes.

### Negative / Trade-offs
- Adds one small leaf crate (`tessera-telemetry`) to the workspace and
  dependency policy.
- Recording allocates a temporary bounded ring buffer (~512 KiB) for the
  duration of an active lease, freed immediately on stop/expiry.
