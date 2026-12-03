---
id: ADR-0276
title: "Multi-GPU: one render device, per-output scanout devices, explicit cross-device copies"
status: accepted
date: 2026-11-28
scope: platform/drm, runtime/output_target, wayland/dmabuf, composite/presentation
superseded_by: null
negative_knowledge: true
---

# 0276. Multi-GPU: One Render Device, Per-Output Scanout Devices, Explicit Cross-Device Copies

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Related: [ADR-0247](0247-per-output-render-targets.md),
  [ADR-0249](0249-presentation-groups-and-per-output-pacing.md),
  [ADR-0266](0266-linux-drm-syncobj-v1-explicit-synchronization.md),
  [ADR-0274](0274-per-output-color-pipelines.md)

---

## Context and Problem Statement

The DRM backend opens the first `/dev/dri/card*` that yields usable outputs
(or `TESSERA_DRM_DEVICE`) and ignores every other GPU. On hybrid laptops the
external ports are often wired to the discrete GPU while the panel hangs off
the integrated one, and docks and USB-C display adapters add further KMS
devices. Displays on any card but the chosen one are invisible.
`linux-dmabuf` feedback names one main device, so clients cannot learn that
a surface would scan out more cheaply on another GPU.

Per-output render targets (ADR-0247) already give each CRTC its own
mode-sized, exportable target with its own commit and pacing group, which
is the seam a second scanout device needs.

## Decision Drivers

- Every connected display lights up, whichever GPU drives it.
- One render device keeps the scene, effects, and client textures in one
  memory domain. Cross-device work happens only at the scanout boundary.
- Hybrid laptops must not keep the discrete GPU awake just to compose a
  static desktop, yet discrete-GPU fullscreen clients on discrete-wired
  outputs must still reach zero-copy direct scanout.
- Every cross-device transfer is explicit, fenced, posted-write (never
  uncached cross-PCIe scanout reads), and observable.

## Considered Options

- **Option 1**: One *render device* composes everything. Each output
  belongs to a *scanout device*, which is the KMS card that owns its CRTC.
  An output target on a foreign scanout device is imported there directly
  when the buffer is peer-importable, and otherwise copied into a linear
  staging buffer allocated in scanout-readable / system memory for that
  device.
- **Option 2**: One compositor instance (renderer + scene) per GPU.
- **Option 3**: Render on the GPU that owns each output.

## Decision Outcome

Chosen option: Option 1.

1. **Discovery and deterministic render-device selection.**
   Enumerate every KMS-capable `/dev/dri/card*` (not just the first usable
   one) and its render node. Each card with active outputs becomes a
   `ScanoutDevice` with its own DRM fd, epoll source, atomic state, plane
   cache, framebuffer cache, and `PresentationGroup` boundary (an atomic
   commit never spans two cards).

   The single *render device* is chosen deterministically by
   `select_render_device`:
   1. Explicit override (`TESSERA_DRM_DEVICE` / `TESSERA_RENDER_DEVICE`)
      when present;
   2. Otherwise, consider only cards that currently drive at least one
      connected output (so a desktop whose monitors are all plugged into the
      dGPU never renders on an unused iGPU);
   3. Among active-output cards, prefer the card driving an `Internal` panel
      (or `boot_vga` / integrated GPU), preserving discrete-GPU RTD3 power
      savings on hybrid laptops.

2. **Ownership, mirrors, and bypass boundaries.**
   Each output records its scanout device (`dev_t` and card index) and
   whether it is *local* (same GPU as the render device) or *foreign*.
   - **Direct Primary Scanout on foreign outputs:** supported once per-surface
     `linux-dmabuf` feedback advertises the foreign output's `target_device`
     and the client buffer imports cleanly on that scanout card under
     `TEST_ONLY` — giving dGPU games on dGPU-wired external monitors true
     zero-copy direct scanout.
   - **Overlay/Underlay offload on foreign outputs:** disabled in the first
     iteration (rejected before `TEST_ONLY` so foreign outputs never
     coordinate dual-plane cross-device synchronization).
   - **Mirrors:** a foreign output *may* be a mirror destination (reusing its
     standard foreign presentation path), while a foreign output may *not* be
     a mirror source in the first iteration.

3. **Cross-device presentation and PCIe write direction.**
   For an output on a foreign scanout device:
   - Try direct peer import of the render target's dma-buf on the foreign
     scanout card first (using the intersection of linear/shared modifiers
     both devices support).
   - If direct peer import fails, allocate a linear staging dma-buf on the
     scanout device (or system-memory GTT) and copy from the render device
     into it via a posted write — **never** letting the scanout GPU perform
     uncached cross-PCIe reads from render-GPU VRAM.
   - The copy waits on the render fence; the scanout card's atomic commit
     waits on the copy's completion sync file (`IN_FENCE_FD`), converting
     `drm_syncobj` timelines (ADR-0266) at the device boundary.
   - Each foreign output records its active transport (`DirectPeerImport` vs
     `LinearStagingCopy`) and copy cost so slow paths are observable.

4. **Per-surface `linux-dmabuf` v4 feedback.**
   Default feedback names the render device as `main_device`. Per-surface
   feedback adds a `SCANOUT` tranche targeting the scanout device (`dev_t`)
   of the output the surface predominantly occupies, and re-sends feedback
   whenever the surface moves to an output owned by a different scanout
   device so clients can reallocate for zero-copy direct scanout.

5. **Hotplug and device loss.**
   Each scanout card is tracked independently. Removing a secondary scanout
   card (e.g. USB-C dock unplug) removes its outputs like connector unplug
   without tearing down the render device or primary outputs. Losing the
   render device itself triggers backend epoch loss
   (`PresentationAvailability::BackendUnavailable`).

### Invariants & Behavioral Boundaries

- `[INV-ARCH-173] One Render Device, Explicit Fenced Cross-Device Scanout.`
  Exactly one render device composes every frame; every output belongs to an
  explicit scanout device; no atomic commit spans two DRM cards; and no
  buffer reaches a foreign scanout device without either a proven peer import
  or an explicit fenced linear copy.
  **Enforcement:**
  `test_inv_arch_173_render_device_selection_prefers_active_internal_boot_vga`,
  `test_inv_arch_173_presentation_groups_never_span_scanout_devices`,
  `test_inv_arch_173_foreign_output_policy_allows_direct_scanout_and_mirror_dst_only`,
  `test_inv_arch_173_cross_device_transfer_selects_peer_or_fenced_staging`, and
  `test_inv_arch_173_per_surface_dmabuf_feedback_targets_surface_scanout_device`.

## Rejected Alternatives & Negative Knowledge

### Option 2: One compositor per GPU
- **Why rejected**: Windows move between outputs. Splitting the scene across
  processes or renderers duplicates textures and breaks one-scene semantics
  (stacking, effects, capture) at GPU boundaries.

### Option 3: Render on the GPU that owns each output
- **Why rejected**: Every client buffer would need import on every GPU, and
  effects (backdrop blur, shadows) would run per GPU. The cross-device
  traffic moves from one copy per presented frame to every client texture.

### Always select the discrete GPU as the render device
- **Why rejected**: Keeps the discrete GPU permanently awake on hybrid
  laptops during desktop work, burning 10–25 W of idle power, while per-surface
  `target_device` feedback already gives discrete-GPU fullscreen clients
  zero-copy direct scanout on discrete-wired outputs.

### Copy through system memory with the CPU
- **Why rejected**: Full-resolution, full-rate copies saturate the CPU. GPU
  posted-write copies into a linear staging buffer, or a peer import, are the
  only sustainable paths.

## Consequences

### Positive
- Hybrid laptops and USB-C display docks light every connected display while
  preserving discrete-GPU power management on the desktop.
- Fullscreen discrete-GPU clients on discrete-wired outputs reach zero-copy
  direct scanout via per-surface `target_device` feedback.
- Removing a secondary GPU / dock cleanly tears down only that card's outputs.

### Negative / Trade-offs
- The staging copy costs PCIe write bandwidth per presented frame on foreign
  outputs that cannot peer-import.
- The DRM backend manages a set of independent `ScanoutDevice`s with per-card
  fds, epoll dispatch, and atomic commits.

### Implementation Notes

- **Discovery and selection.** `drm/multi_gpu.rs::open_all_cards_and_outputs`
  probes every candidate card and records `CardDescriptor`
  (`has_active_outputs`, `has_internal_panel`, `boot_vga`, `is_integrated`).
  `select_render_device` is a pure function over those descriptors and is
  covered by `test_inv_arch_173_render_device_selection_prefers_active_internal_boot_vga`.
- **Card identity.** Each output carries `OutputScanoutDevice { dev_id,
  foreign }`; the model, the protocol (`OutputInfo::scanout_device`), and the
  DRM backend share one meaning for `dev_id` (Linux `dev_t` of the KMS node).
- **Independent presentation.** `SecondaryScanoutCard` owns its DRM fd, plane
  cache, page-flip tracking, and poll source; `DrmBackend::present_targets`
  partitions render targets by card and never builds an atomic request that
  spans two devices (`test_inv_arch_173_presentation_groups_never_span_scanout_devices`
  asserts the same boundary in the pure topology layer).
- **Transfers.** `select_cross_device_transfer` decides peer import versus
  fenced linear staging; the staging path waits on the render export's acquire
  fence, performs a posted write into scanout-owned linear memory, and records
  `last_copy_us` for observability.
- **Feedback.** `Server::set_output_dmabuf_scanout` /
  `refresh_surface_dmabuf_feedback` re-send `linux-dmabuf` v4 feedback only to
  surfaces whose resolved `(target_device, scanout_indices)` changed, so a
  window that crosses GPUs gets a new preferred `SCANOUT` tranche
  (`test_inv_arch_173_per_surface_dmabuf_feedback_targets_surface_scanout_device`).
