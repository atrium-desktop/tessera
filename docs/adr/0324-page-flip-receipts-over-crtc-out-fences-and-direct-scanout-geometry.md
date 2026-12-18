---
id: ADR-0324
title: "Page-flip receipts over CRTC OUT_FENCE_PTR and mode-sized direct scanout"
status: accepted
date: 2026-12-18
scope: platform, drm, wayland, runtime
amends: [ADR-0264, ADR-0323]
superseded_by: null
negative_knowledge: true
---

# 0324. Page-flip receipts over CRTC OUT_FENCE_PTR and mode-sized direct scanout

- Status: Accepted
- Date: 2026-12-18
- Amends: [ADR-0264](0264-fail-safe-sync-fence-merging-and-subset-out-fences.md), [ADR-0323](0323-shm-snapshot-storage.md)

## Context and Problem Statement

Three production regressions were traced on Intel Arrow Lake-P (`i915`,
`3072x1920@120Hz`):

1. **Client crashes via `CRTC OUT_FENCE_PTR`**:
   Direct scanout and KMS overlay commits requested `CRTC OUT_FENCE_PTR`
   (`drm_crtc_fence`) and transferred that `sync_file` directly to clients
   (Flatpak Chrome) via `wp_linux_drm_syncobj_v1` / `DMA_BUF_IOCTL_IMPORT_SYNC_FILE`.
   When Chrome queried `SYNC_IOC_FILE_INFO` on the imported fence, Linux hit
   `kernel BUG at drivers/gpu/drm/drm_crtc.c:161` in
   `drm_crtc_fence_get_driver_name`, killing the client process.
2. **Direct scanout geometry & PSR2 Selective Fetch**:
   `DrmBackend::present_scanout` committed direct client buffers with
   `PrimaryScanoutGeometry::UnionLayout` (incorrect on non-zero output origins)
   and union-space `FB_DAMAGE_CLIPS` (causing per-frame property blob churn and
   `i915: Selective fetch area calculation failed in pipe A`).
3. **Watchdog & SHM stall attribution**:
   `event_loop.rs` reported `server.dispatch()` and `prepare_iteration()` under
   a single elapsed timer, obscuring 130–175 ms stalls caused by SHM snapshot
   repairs reading uncached WC `UploadBuffer` memory (fixed in Optics ADR-0209).

## Architectural Decisions

1. **Never export `CRTC OUT_FENCE_PTR` (`drm_crtc_fence`) to clients**:
   Every DRM atomic commit already requests `PAGE_FLIP_EVENT`, which the kernel
   signals in the exact same vblank IRQ (`drm_crtc_send_vblank_event`).
   `commit_scanout`, `present_overlay_only`, and secondary-card direct scanout
   return `CompletionFence::Display` (`FlipReceipt`) whenever KMS scanout
   retirement is required. `reap_retired_buffers()` runs immediately on the
   page-flip wakeup in `server.dispatch()` and signals `wp_linux_drm_syncobj_v1`
   / `wl_buffer.release` cleanly without ever handing a `drm_crtc_fence` fd to
   external processes.
2. **Fail-safe lost-flip recovery (`PlaneSlot::recover_lost_flip`)**:
   Because every direct-scanout and overlay commit now attaches a
   `FlipReceipt`, `recover_lost_presentation` must not skip slots with
   `flip_completion.is_some()`. Instead, `PlaneSlot::recover_lost_flip` rotates
   `flip_identity`, retires (`FlipState::Retired`, never `Presented`) any lost
   receipt so retired client buffers unblock while `SecureFlip::presented_on`
   remains `false`, and clears `pending`.
3. **Mode-sized direct scanout with NULL `FB_DAMAGE_CLIPS`**:
   `DrmBackend::present_scanout` uses `PrimaryScanoutGeometry::ModeSizedTarget`
   and NULL `FB_DAMAGE_CLIPS` (`Some(&[])`), matching
   `present_render_targets_with_overlays` and removing the unused `damage`
   parameter from `Host::present_scanout` / `DrmBackend::present_scanout`.
4. **Stall observability**:
   - The iteration watchdog logs `wayland_dispatch` and `prepare` durations
     separately.
   - `apply_committed_buffer` warns whenever a single SHM `Snapshot::repair`
     exceeds 16 ms.

## Rejected Alternatives & Negative Knowledge

- **Keeping `OUT_FENCE_PTR` and filtering only specific clients**:
  `OUT_FENCE_PTR` offers zero wakeup or latency reduction when `PAGE_FLIP_EVENT`
  is already armed, adds 4 extra ioctls per frame, and exposes kernel
  `drm_crtc_fence` objects to untrusted userspace.
- **Skipping `slot.flip_completion.is_some()` in `recover_lost_presentation`**:
  Permanently wedges the display if a page-flip event is ever lost during
  direct scanout or overlay offload.
