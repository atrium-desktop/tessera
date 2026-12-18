---
id: ADR-0325
title: "Two-slot staged DMA-BUF pacing, minimal atomic async flips, and overlay transition fallback"
status: accepted
date: 2026-12-18
scope: wayland, platform, drm
amends: [ADR-0219, ADR-0302]
superseded_by: null
negative_knowledge: true
---

# 0325. Two-slot staged DMA-BUF pacing, minimal atomic async flips, and overlay transition fallback

- Status: Accepted
- Date: 2026-12-18
- Amends: [ADR-0219](0219-asynchronous-direct-scanout-and-wp-tearing-control.md), [ADR-0302](0302-end-to-end-high-priority-presentation-and-slow-client-isolation.md)

## Context and Problem Statement

Four production issues were traced on Intel Arrow Lake-P (`i915`,
`3072x1920@120Hz` eDP with PSR2) while running Vulkan (`X4: Foundations`,
`VK_PRESENT_MODE_IMMEDIATE_KHR` + `wp_linux_drm_syncobj_v1` +
`wp_tearing_control_v1`) and OpenGL (`Minecraft`) fullscreen games:

1. **Fullscreen livelock / starvation in single-slot `staged_dmabuf`**:
   ADR-0302 held unsignaled dma-buf commits in a single latest-wins
   `staged_dmabuf` slot and immediately signaled `syncobj_release` /
   `WL_BUFFER_RELEASE` on superseding commits. When an `IMMEDIATE`-mode 3D
   client submitted frames faster than the GPU finished them (e.g. 8.33 ms CPU
   pacing vs. >15 ms GPU render time), every new commit evicted the in-flight
   staged frame before its acquire fence could signal, immediately released its
   buffer back to the client, and reset `staged_at_ns`. Neither fence promotion
   nor the 250 ms `STAGED_DMABUF_HOLD_DEADLINE_NS` ever fired, freezing the
   screen indefinitely until focus/layer changes slowed client submission.
2. **110 ms main-thread stall on unsignaled `IN_FENCE_FD` in direct scanout**:
   When a force-promoted (or first-frame) client buffer still carried an
   unsignaled acquire fence, `present_scanout` passed that `IN_FENCE_FD` into
   `i915` `atomic_commit(NONBLOCK)`, stalling the realtime frame thread for
   110.2 ms.
3. **120 Hz `PAGE_FLIP_ASYNC` `EINVAL` spam and redundant sticky KMS properties**:
   `commit_scanout` attached `DRM_MODE_PAGE_FLIP_ASYNC` to the full
   `AtomicModeReq` (connector/CRTC/cursor/geometry/`IN_FENCE_FD`/`FB_DAMAGE_CLIPS`).
   Linux DRM rejects non-`FB_ID` properties and `IN_FENCE_FD` on atomic async
   flips (and eDP PSR2 panels may reject async flips altogether). Because
   rejections were never cached per output, every direct-scanout frame incurred
   two `atomic_commit` ioctls and a `WARN` log. Steady-state commits also
   re-submitted unchanged sticky connector/CRTC properties (`Colorspace`,
   `HDR_OUTPUT_METADATA`, `max bpc`, `content type`, `VRR_ENABLED`, `MODE_ID`,
   `ACTIVE`) on every vblank.
4. **Spurious Vulkan `OutputTarget` teardown on fullscreen exit**:
   Leaving fullscreen to a windowed overlay triggered `overlay_transition`
   `TEST_ONLY` in `commit_scanout`, which returned `DrmError::Io(EINVAL)`
   instead of `DrmError::ScanoutUnsupported` (unlike `present_overlay_only`).
   `output_target_render` treated that as a permanent failure and destroyed and
   recreated `eDP-1`'s Vulkan `OutputTarget` twice in a row.

## Architectural Decisions

1. **Two-slot staged DMA-BUF queue (`staged_dmabuf` + `queued_staged_dmabuf`)**
   *(Amends ADR-0302 `[INV-ARCH-103]`)*:
   - On non-panel client surfaces, the front slot (`staged_dmabuf`) holds the
     oldest advancing unsignaled commit with an armed epoll watch on its
     `sync_file`. Newer unsignaled commits never evict the front slot or reset
     its `staged_at_ns`; instead they supersede only the back latest-wins slot
     (`queued_staged_dmabuf`).
   - If the front commit's fence has already signaled when a new commit arrives,
     the front commit promotes immediately so the new commit takes the front
     slot. When the front commit promotes, the back commit slides forward, arms
     its epoll watch, and promotes in the same pass if its own fence is already
     signaled.
   - If a newer commit arrives whose acquire fence is already signaled, it
     retires both slots (merging their damage) and latches immediately.
   - When retiring a superseded staged commit with `syncobj_release`, transfer
     its unsignaled `acquire_fence` to the release timeline point (falling back
     to immediate completion if unavailable) so the client does not spin-reuse a
     buffer whose GPU write is still in flight.
   - Supervised shell panels retain single-slot staging to stay lockstep with
     `ShellPanelRec` role state.

2. **Signaled-only client fences on direct KMS paths**:
   - `present_scanout`, `import_overlay_scanout`, and secondary-card
     `present_direct_scanout` reject unsignaled client acquire fences with
     `DrmError::ScanoutUnsupported`, delegating them to Vulkan compositing where
     the GPU queue awaits the semaphore asynchronously without blocking the
     compositor main thread.
   - Already-signaled client acquire fences omit `IN_FENCE_FD` entirely,
     eliminating `dup()`/kernel-fence overhead and satisfying Linux DRM's
     `PAGE_FLIP_ASYNC` contract.

3. **Minimal `FB_ID`-only `PAGE_FLIP_ASYNC`, per-output capability caching, and
   sticky output property diffing** *(Amends ADR-0219)*:
   - `PlaneSlot` tracks `CommittedOutputProps` (`signaled_mode`, `content_type`,
     `vrr_enabled`) and `async_flip_unsupported`; `PrimaryScanout` tracks its
     `(DrmFourcc, DrmModifier, (u32, u32))` layout; `DrmBackend` tracks
     `cursor_dirty`.
   - Steady-state commits (`modeset_done == true`) omit `connector_crtc_id`,
     `crtc_mode_id`, `crtc_active`, and any sticky property group unchanged
     since the last accepted commit (matching secondary-card commits).
   - `PAGE_FLIP_ASYNC` is attempted only on a single steady-state output when no
     modeset, overlay transition, cursor update, sticky property change, layout
     change, or acquire fence is present, using a minimal `AtomicModeReq`
     containing only Primary `FB_ID`.
   - A permanent rejection (`EINVAL`/`EOPNOTSUPP`) sets
     `slot.async_flip_unsupported = true` and logs once at `INFO` until the next
     modeset or slot rebuild.

4. **Non-modeset `overlay_transition` rejections map to `ScanoutUnsupported`**:
   - Both `TEST_ONLY` and real `atomic_commit` failures during a non-modeset
     `overlay_transition` map non-transient errors to
     `DrmError::ScanoutUnsupported` without disabling the hardware cursor or
     triggering `OutputTarget` recreation, matching `present_overlay_only`.

5. **Observability (`tessera::app_frame` & DRM debug logs)**:
   - `tessera::app_frame` emits `event=stage slot=front|queued` and
     `event=supersede slot=front|queued fence_transferred=true|false` alongside
     `event=commit` and `event=promote`.
   - DRM logs unsignaled-fence scanout fallbacks and overlay-transition
     fallbacks at `DEBUG`, and per-output async-flip disablement once at `INFO`.

## Rejected Alternatives & Negative Knowledge

- **Single-slot latest-wins `staged_dmabuf` with immediate `syncobj_release`**:
  Guaranteed starvation/livelock whenever an `IMMEDIATE`-mode client's CPU
  submission cadence is faster than its GPU frame time.
- **Submitting full `AtomicModeReq` with `PAGE_FLIP_ASYNC` without layout check
  or rejection caching**:
  Rejected by Linux DRM on every frame when `IN_FENCE_FD` or non-`FB_ID`
  properties are present; without layout verification (`cur.layout == next.layout`),
  a one-time format/modifier change would falsely poison `async_flip_unsupported`.
