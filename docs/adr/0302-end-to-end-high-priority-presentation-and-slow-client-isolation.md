---
id: ADR-0302
title: "End-to-End High-Priority Presentation: Observable GPU Preemption, Bounded Realtime CPU Watchdog, Elevated Shell UI, and Non-Blocking Slow-Client Isolation"
status: accepted
date: 2026-12-09
scope: optics-gfx, tessera-platform, tessera-wayland, tessera, tessera-shell-client, system
superseded_by: null
negative_knowledge: true
---

# 0302. End-to-End High-Priority Presentation and Slow-Client Isolation

- Status: Accepted
- Date: 2026-12-09
- Deciders: Tessera Maintainers
- Amends: [ADR-0266](0266-linux-drm-syncobj-v1-explicit-synchronization.md), [ADR-0280](0280-scheduling-privilege-is-granted-by-the-user-manager.md), [ADR-0285](0285-scheduling-protection-is-layered-not-switched.md), [ADR-0297](0297-shell-client-panel-role-and-supervision.md)
- Amended by: [ADR-0305](0305-init-and-drop-capabilities-minimal-realtime-and-cgroup-memory-chain.md) — *Init-and-drop capabilities, minimal realtime scope, and full cgroup v2 MemoryLow propagation*: `CAP_SYS_NICE` is permanently dropped via `capset(2)` immediately after Vulkan device and frame-thread initialization, and `FrameFeeder` moves out of RT to `SCHED_OTHER nice -5`

---

## Context and Problem Statement

Tessera already shields its compositor frame loop against CPU contention (`SCHED_FIFO`/`SCHED_RR` + `mlockall(MCL_CURRENT)` + systemd user-manager limits) and bypasses 3D composition via KMS Hardware Cursor, Direct Scanout, Overlay, and Video Underlay planes. However, four concrete gaps still allow a saturated GPU, a CPU-heavy build, or a single stalled GPU client to degrade desktop responsiveness:

1. **Silent GPU preemption loss (`VK_KHR_global_priority`)**: `optics-gfx` already requests `VK_QUEUE_GLOBAL_PRIORITY_HIGH_KHR` in `vkCreateDevice`, but silently falls back to `MEDIUM` when `VK_ERROR_NOT_PERMITTED_KHR` is returned. Linux DRM drivers (AMDGPU, i915/Xe, NVIDIA) gate high/realtime GPU queue priority on `CAP_SYS_NICE` — *not* on `RLIMIT_RTPRIO` or `RLIMIT_NICE`. Because neither `optics-gfx` nor `tessera` exposes the achieved queue priority or verifies `CAP_SYS_NICE` at startup, GPU preemption silently fails in production whenever a 3A game or heavy compute workload saturates the GPU and the compositor must composite (windowed games, shell sheets, workspace animations).
2. **Unbounded `SCHED_FIFO` without kernel `RLIMIT_RTTIME`**: The frame loop runs in `SCHED_FIFO` without a kernel realtime CPU burst cap. A bug causing an infinite loop on the frame thread would starve a core indefinitely.
3. **Unprioritized GPU device in supervised desktop shell (`tessera-shell`)**: While `tessera-shell` (ADR-0297) already runs at elevated CPU priority (`SUPERVISED_UI_NICE = -5`), its Vulkan device did not opt into semantic high-priority queue negotiation or report its achieved queue priority.
4. **Synchronous acquire-fence stalls and slow-client GPU coupling**:
   - `SyncobjTimeline::export_point_sync_file` blocks the frame thread for up to 2 ms (`SAMPLE_ACQUIRE_AVAILABLE_WAIT_NS`) waiting for a future timeline point to materialize.
   - When a slow GPU client commits a new dma-buf whose acquire fence is not yet signaled, `surface_commit` immediately replaces the surface's already-signaled `current` buffer. Sampling that unsignaled buffer into the compositor's Vulkan render pass forces the compositor's own GPU submission to wait on the slow client's fence, dragging a 120 Hz desktop down to the slow client's frame rate.

---

## Decision Drivers

- **Zero silent degradation**: If the kernel denies GPU preemption (`CAP_SYS_NICE`) or CPU realtime privileges, report it once at startup with the exact remediation.
- **KISS & Occam's razor**: Use standard Linux kernel primitives (`VK_KHR_global_priority`, `CAP_SYS_NICE`, `RLIMIT_RTTIME`, `setpriority`, non-blocking `poll(POLLIN, 0)`) without adding D-Bus daemons (`rtkit`) or complex thread pools.
- **No slow client can ever stall the frame thread or the compositor GPU queue**: Neither CPU sampling nor GPU composition may wait on an unsignaled client acquire fence when a previously signaled buffer exists.
- **Clean break**: Remove the 2 ms synchronous `SAMPLE_ACQUIRE_AVAILABLE_WAIT_NS` frame-thread wait outright rather than keeping a fallback flag.

---

## Decision Outcome

We close all four gaps as one coherent priority-and-isolation contract:

### 1. Observable, Tiered GPU Global Queue Priority (`optics-gfx` + `tessera-platform` + `tessera-shell-client`)
- Add semantic feature bit `OPTICS_GFX_DEVICE_FEATURE_HIGH_PRIORITY_QUEUE` (`DeviceFeatures::HIGH_PRIORITY_QUEUE`) and read-only query `optics_gfx_device_queue_global_priority(device)` returning `Medium | High | Realtime`.
- When `HIGH_PRIORITY_QUEUE` is requested (optional or required) and `VK_KHR_global_priority` / `VK_EXT_global_priority` is advertised, `optics-gfx` negotiates strictly in order: **`REALTIME` → `HIGH` → `MEDIUM`** (handling `VK_ERROR_NOT_PERMITTED_KHR` / `VK_ERROR_INITIALIZATION_FAILED`). `OPTICS_GFX_DEVICE_FEATURE_HIGH_PRIORITY_QUEUE` is set in `enabled_features` iff `HIGH` or `REALTIME` was actually granted.
- Both `tessera-platform` (DRM host) and `tessera-shell-client` request `DeviceFeatures::HIGH_PRIORITY_QUEUE` as an optional feature and log the achieved GPU queue priority explicitly.
- `tessera/src/runtime/sched/delegation.rs` inspects effective `CAP_SYS_NICE` from `/proc/self/status` (`CapEff` bit 23) alongside `RLIMIT_RTPRIO` / `RLIMIT_NICE` / `RLIMIT_MEMLOCK` and reports missing GPU preemption capability once at startup with the exact `setcap cap_sys_nice+ep` remediation.

### 2. Kernel `RLIMIT_RTTIME` Watchdog with `SIGXCPU` Graceful Demotion (`tessera`)
- When the frame thread successfully enters `SCHED_FIFO` or `SCHED_RR`, install an async-signal-safe `SIGXCPU` handler before arming a bounded kernel `RLIMIT_RTTIME` ceiling (500 ms soft / 1000 ms hard, clamped to any stricter existing hard limit). If a runaway frame loop ever hits the soft limit, `SIGXCPU` demotes the thread cleanly back to `SCHED_OTHER` instead of letting the kernel's default `SIGXCPU` action kill the desktop session; the hard limit remains the final kernel backstop.
- Keep `tessera-shell` at `SUPERVISED_UI_NICE = -5` (below the compositor frame thread's `SCHED_FIFO` / `nice -10`, above ordinary `nice 0` applications and `nice +10` background workers) and extend its Vulkan device initialization to request `DeviceFeatures::HIGH_PRIORITY_QUEUE` optionally.

### 3. Non-Blocking Slow-Client Acquire-Fence Isolation (`tessera-wayland` + `tessera`)
- **Zero CPU blocking at sample time**: Remove the 2 ms synchronous wait (`SAMPLE_ACQUIRE_AVAILABLE_WAIT_NS`) from `SyncobjTimeline::export_point_sync_file`; materializing a timeline point on the frame loop is strictly non-blocking (`wait_available_ns = 0`).
- **Deferred Ready Latch with Zero-Polling Epoll Wakeup**:
  - When a surface that is already mapped with a valid `dmabuf` commits a new dma-buf whose acquire fence — whether explicit (`sync_file` / `wp_linux_drm_syncobj_v1`) or implicit (exported via `DMA_BUF_IOCTL_EXPORT_SYNC_FILE` with `DMA_BUF_SYNC_READ` on Linux ≥ 6.0 for legacy OpenGL/EGL/XWayland clients) — is **not yet signaled** (verified via non-blocking `poll(fd, POLLIN, 0)`), the compositor **does not** overwrite the currently displayed buffer or pollute the current frame's damage, `frame_callbacks`, or `presentation_feedback`.
  - The incoming buffer, damage, `frame_callbacks`, and `presentation_feedback` are held in a single-slot latest-wins `staged_dmabuf`. Its materialized `sync_file` fd is registered directly on the Wayland `wl_event_loop` using `wl_event_loop_add_fd` with `WL_EVENT_READABLE`.
  - When the fence signals or the 250 ms hold-back deadline expires, promotion removes the watch, installs the buffer and its callbacks, advances `generation`, and merges the staged damage into the live surface's unpresented damage. Unknown damage, changed sampling or appearance, and an exhausted rectangle budget require full surface damage. Metadata applied while the buffer is staged also invalidates pixels from the retained buffer.
  - The supervised desktop panel also stages its first DMA-BUF when its
    explicit or exported implicit acquire fence is pending. The rest of the
    desktop keeps presenting. An epoll-watched panel buffer waits for its
    signal even across the generic 250 ms deadline. Promotion publishes its
    placement, paint clip, backdrop bodies and callbacks together.
  - If a newer commit supersedes a staged frame, the old buffer is released immediately, its `presentation_feedback` is discarded, and its `frame_callbacks` are preserved. The replacement inherits the superseded damage because the client's latest buffer incorporates those changes.
  - Unmapped surfaces (first frame) latch immediately so initial window mapping is never delayed.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-101] Observable GPU Queue Priority`: `optics_gfx::Device::queue_global_priority()` must reflect the exact `VkQueueGlobalPriorityKHR` granted by `vkCreateDevice`, never the requested value.
- `[INV-ARCH-102] Zero Frame-Thread Syncobj Blocking`: No frame-loop path may call `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT` with a non-zero timeout.
- `[INV-ARCH-103] Staged Slow-Client Isolation`: A mapped dma-buf surface with an unsignaled acquire fence must keep presenting its last signaled buffer until the new fence signals (or hits the bounded hold-back deadline), so a slow GPU client never stalls the compositor's 120 Hz render pass.
- `[INV-ARCH-104] Bounded Realtime Execution`: Entering `SCHED_FIFO`/`SCHED_RR` installs `RLIMIT_RTTIME` within the existing hard limit, ensuring runaway realtime bugs cannot hang the host.

---

## Rejected Alternatives & Negative Knowledge

### D-Bus `rtkit` Integration
- **Why considered**: GNOME/Mutter uses `rtkit-daemon` to obtain `SCHED_RR` and `RLIMIT_RTTIME` without systemd drop-ins.
- **Why rejected**: `rtkit` cannot grant `CAP_SYS_NICE` (which Linux DRM drivers require for `VK_KHR_global_priority` anyway), adds a D-Bus round-trip on startup, and duplicates the `user@.service.d` delegation model already established in ADR-0280.

### Full Multi-Frame Wayland Commit Queue (FIFO Transaction Queue)
- **Why considered**: Queuing arbitrary numbers of pending `wl_surface.commit` transactions per surface until each acquire fence signals.
- **Why rejected**: Violates KISS and introduces unbounded buffer retention and state-ordering complexity. A single latest-wins `staged_dmabuf` slot per surface isolates slow GPU clients completely with O(1) memory and immediate buffer release when superseded.

---

## Consequences

### Positive
- Full end-to-end priority stack: CPU (`SCHED_FIFO` + `RLIMIT_RTTIME` + elevated `tessera-shell`), GPU (`REALTIME`/`HIGH` Vulkan queue + `CAP_SYS_NICE` verification), KMS Planes, and non-blocking slow-client isolation.
- Zero silent fallbacks: startup logs and `delegation` report exact CPU limits, `CAP_SYS_NICE`, and achieved GPU queue priority.
- A stalled 5 FPS game or broken GPU client can no longer drag down the 120 Hz desktop compositor.

### Negative / Trade-offs
- Operators who want hardware GPU preemption in addition to CPU realtime must grant `cap_sys_nice+ep` to `/usr/bin/tessera` (documented in `tessera.service` and startup diagnostics); without it, everything still starts cleanly on `MEDIUM` GPU priority.
- Holding back an unsignaled client buffer until it signals adds up to one refresh interval of latency for that specific slow client, which is strictly preferable to stalling the entire desktop.
