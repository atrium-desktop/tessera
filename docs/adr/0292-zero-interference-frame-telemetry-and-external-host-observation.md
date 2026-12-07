---
id: ADR-0292
title: "Zero-Interference Frame Telemetry and External Host Observation"
status: accepted
date: 2026-12-07
scope: core/observability
superseded_by: null
negative_knowledge: true
---

# 0292. Zero-Interference Frame Telemetry and External Host Observation

- Status: Accepted
- Date: 2026-12-07
- Deciders: Tessera maintainers
- Consulted: Rendering, scheduling, and CLI owners
- Informed: All contributors

---

## Context and Problem Statement

Diagnosing frame drops and desktop stalls under CPU-saturating workloads (such
as full-core Rust compilation on integrated-GPU laptops) requires correlating
three layers on the same timeline:

1. Per-stage compositor frame execution (`cursor`, `shell`, `acquire`,
   `render`, `submit`, `commit`, `sync_wait`) and sub-watchdog refresh-budget
   misses (e.g. 8.33 ms–100 ms at 120 Hz).
2. Live KMS hardware-bypass state (`direct_scanout`, `overlay`, `underlay`,
   `composited`, `cursor_only`).
3. Host pressure outside the compositor (CPU utilization, Linux PSI
   `cpu`/`memory`/`io`, iGPU frequency throttling, compositor DRM render-engine
   busy percentage, and memory/swap/RSS/VmLck).

Drawing an always-on top bar or in-compositor performance HUD defeats the
purpose: any visible shell pixels block full-output direct scanout
(`visible-shell-pixels`), and an overlay-plane HUD displaces the single-overlay
KMS candidate. Reading `/proc` or `/sys` on the realtime `SCHED_FIFO` frame
thread would likewise introduce synchronous filesystem I/O into the hot loop.

## Decision Drivers

- **Strict zero KMS interference**: telemetry must never allocate a Wayland
  surface, paint pixels, or occupy a Primary/Overlay/Underlay/Cursor plane.
- **Zero hot-path allocation or blocking**: per-frame collection runs in both
  production and development sessions with negligible overhead and no locks
  held across IPC readers.
- **Single-screen, single-window testability**: operators must be able to run a
  clean fullscreen direct-scanout workload and either inspect the in-memory
  blackbox afterward, record headless JSONL in the background, or watch live
  from SSH / a secondary display.
- **Complete root-cause attribution**: frame stages, KMS bypass rates, GPU
  frequency/engine busy %, and host CPU/PSI/memory must correlate cleanly.

## Considered Options

- **Option 1: Always-on top bar / compositor-rendered HUD** — Rejected. Blocks
  direct scanout, breaks idle sleep, and contaminates the exact pacing and
  bypass behavior under measurement.
- **Option 2: Separate development-only telemetry build** — Rejected. Real
  stalls occur in daily production sessions; maintaining divergent dev/prod
  behavior violates KISS and hides production regressions.
- **Option 3: Always-on zero-alloc in-compositor blackbox + external CLI host
  observer (`tessera system frame-stats [--watch [ms]]`)** — Chosen.

## Decision Outcome

Chosen option: **Option 3**, splitting responsibilities strictly across the
process boundary:

1. **Compositor (always on, zero pixels, zero file I/O)**:
   - `tessera-composite::presentation::FrameTelemetry` maintains fixed-capacity
     stack/inline ring buffers (`256` recent frames for rolling P50/P95/P99,
     stage avg/max, and bypass path counts; `16` recent watchdog-exceeding slow
     frames).
   - The frame loop records `FrameProfile` without heap allocation and
     publishes `FrameStatsSnapshot` (including `compositor_pid` and bypass path
     counts) via non-blocking `try_write()` to IPC `Request::GetFrameStats`.
   - The deadline watchdog (`compositor.scheduling.watchdog_ms`) remains active
     whenever `watchdog_ms > 0` (independent of `compositor.realtime`) and logs
     the full per-stage breakdown on stall.
2. **External CLI (`tessera-control`, unprivileged client process)**:
   - `tessera system frame-stats` fetches `GetFrameStats` over IPC and samples
     host CPU (`/proc/stat`), Linux PSI (`/proc/pressure/{cpu,memory,io}`),
     memory/swap (`/proc/meminfo`), compositor `VmRSS`/`VmLck`
     (`/proc/<pid>/status`), GPU frequency/busy (`/sys/class/drm/...`), and
     compositor DRM render-engine time (`/proc/<pid>/fdinfo/*`).
   - `--watch [100..=60000]` streams live updates (interactive terminal refresh
     for SSH/secondary displays) or newline-delimited JSONL with `--json` for
     zero-window background recording.

### Invariants & Behavioral Boundaries

- The compositor frame thread **must never** read `/proc` or `/sys` for
  performance telemetry or draw always-on HUD chrome.
- `FrameTelemetry::record` **must never** allocate on the heap or block on IPC
  locks.
- High-frequency scanout transition diagnostics (`direct scanout active` /
  `blocked`) stay at `debug` level so the `SCHED_FIFO` frame loop avoids
  synchronous `stderr` I/O on normal chrome/window transitions; sustained
  blocks continue to emit `warn`.
