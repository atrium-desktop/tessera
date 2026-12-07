---
id: ADR-0289
title: "Frame-loop lock freedom, quiescent chrome retention, and single-surface underlay fallthrough"
status: accepted
date: 2026-12-06
scope: tessera, tessera-shell, tessera-platform, optics
superseded_by: null
negative_knowledge: true
---

# 0289. Frame-Loop Lock Freedom, Quiescent Chrome Retention, and Single-Surface Underlay Fallthrough

- Status: Accepted
- Date: 2026-12-06
- Amended by: [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md)
- Deciders: Tessera Maintainers
- Amends: [ADR-0285](0285-scheduling-protection-is-layered-not-switched.md), [ADR-0286](0286-video-underlay-is-its-own-policy.md)
- Related: [ADR-0223](0223-a-failed-chrome-build-is-isolated-not-fatal.md), [ADR-0277](0277-subsurface-video-underlay-with-primary-hole-punching.md)

---

## Context and Problem Statement

Profiling and cross-repository auditing of `tessera-local` and `optics` uncovered four concrete latency and efficiency regressions:

1. **Priority inversion and per-wakeup overhead on the frame thread**: Even with `SCHED_FIFO` / negative `nice` active (ADR-0280, ADR-0285), `CompositorRuntime::prepare_iteration` unconditionally locked `std::sync::Mutex` handles shared with `nice +10` background threads (`tessera-network`, `tessera-bluetooth`, `notif_queue`), deep-cloned `Vec` snapshots on every wakeup, called `stat()` on `config.toml` per wakeup, and `DrmBackend::poll_round()` allocated a fresh `Vec<libc::pollfd>` on every `poll()`. Under heavy CPU/compile load, preempted `nice +10` workers stalled the frame thread.
2. **Per-frame chrome rebuilds after `Shell::submit()`**: `Shell::submit()` clears `pending_scene = None` while retaining `last_good_scene`, yet `Shell::prepare_frame()` checked `|| self.pending_scene.is_none()`. Every composited frame after any chrome draw bypassed `self.dirty` and rebuilt the entire `optics-ui` widget tree.
3. **Underlay policy gap for single-surface topmost video players**: ADR-0286 enabled video underlay by default while keeping overlay offload behind `TESSERA_OVERLAY_OFFLOAD=1`, but `plan_underlay_layer` unconditionally skipped `is_topmost && window_surface_count <= 1`, assuming overlay offload would handle it. Single-surface video windows that missed primary direct scanout fell straight into 2-pass `RGBA16F` GPU composition.
4. **Redundant scratch allocation + double CPU copy for strided SHM uploads in `optics`**: `optics_gfx_image_update_region` allocated a heap scratch buffer to pack strided rows and copied again into Vulkan staging memory instead of packing directly into mapped staging memory.

## Decision

1. **Keep the frame thread lock-free against `nice +10` workers**:
   - `NetworkHandle` and `BluetoothHandle` expose a lock-free `AtomicU64` `revision()` and a non-blocking `try_snapshot()` (`try_lock`). `prepare_iteration` reconciles only when the revision advances and never blocks if a background worker holds the lock.
   - `notif_queue.expire(...)` uses `try_lock()`.
   - Config hot-reload `stat()` is paced at 500 ms.
   - `DrmBackend` reuses a persistent `poll_fds: Vec<libc::pollfd>` across `poll_round()` calls.
2. **Gate quiescent `Shell::prepare_frame` on both `pending_scene` and `last_good_scene`**:
   - Rebuild only when `dirty || input_active || anim_pending || damage_pending || caret_tick_due || retry_due || (pending_scene.is_none() && last_good_scene.is_none())`. Static chrome reuses `last_good_scene` across frames without invoking `optics-ui`.
3. **Allow single-surface topmost windows to fall through to underlay when overlay offload is disabled**:
   - `plan_underlay_layer` skips `is_topmost && window_surface_count <= 1` **only** when `self.overlay_offload_enabled` is `true`.
4. **Pack strided SHM uploads directly into Vulkan staging memory in `optics`**:
   - `optics_gfx_vk_upload_to_image_strided` writes strided (and optionally premultiplied) rows straight into `staging->alloc.mapped`, eliminating the scratch allocation and second CPU copy while keeping `optics` ADR-0069 linear `RGBA16F` compositing intact.

## Consequences

- The frame loop cannot suffer priority inversion from `nice +10` network/bluetooth/notification workers and performs zero heap allocations per `poll()` or per quiescent wakeup.
- Steady-state composited frames (e.g., video or scrolling with static Dock/HUD) stop rebuilding `optics-ui` every frame.
- Single-surface video players can now enter KMS underlay in default sessions without enabling `TESSERA_OVERLAY_OFFLOAD=1`.
