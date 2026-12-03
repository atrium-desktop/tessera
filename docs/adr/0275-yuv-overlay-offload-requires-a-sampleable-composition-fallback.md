---
id: ADR-0275
title: "YUV overlay offload requires a sampleable composition fallback first"
status: accepted
date: 2026-11-28
scope: composite/presentation, platform/drm, wayland/dmabuf, optics-gfx dependency
superseded_by: null
negative_knowledge: true
---

# 0275. YUV Overlay Offload Requires a Sampleable Composition Fallback First

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Related: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md),
  [ADR-0270](0270-scaled-and-cropped-overlay-candidates-and-kernel-rejection-memo.md),
  [ADR-0274](0274-per-output-color-pipelines.md)

---

## Context and Problem Statement

Video decoders produce YUV buffers (NV12, P010, and similar). Scanning them
out on an overlay plane avoids both a GPU color conversion and a full-window
blit. After ADR-0269 and ADR-0270, the overlay planner accepts floating,
scaled, and cropped RGB candidates. YUV is the remaining step for windowed
video.

Three facts block it today:

1. **The fallback cannot sample YUV.** `optics_gfx_image_import_dmabuf`
   refuses `plane_count != 1`, and its header lists YCbCr conversion as
   future work. Tessera pins optics v0.0.89.
2. **The protocol path is single-plane.** The `linux-dmabuf` params handler
   rejects `plane_idx != 0`, and `SurfaceDmabuf` and the KMS client import
   descriptor carry one fd/offset/stride.
3. **Tessera never advertises YUV.** `linux-dmabuf` advertises four 32-bit
   RGB fourccs, so no client allocates YUV for Tessera today.

Every bypass in Tessera rests on one contract: a refused `TEST_ONLY` or
commit falls back to composition (ADR-0235, `[INV-ARCH-128]`). A format the
compositor cannot sample has no fallback. Advertising YUV before the
renderer samples it would turn every refused plane into a missing window.

## Decision Drivers

- The composition fallback must exist for every advertised format.
- The order of work must keep each step shippable on its own.

## Decision Outcome

YUV overlay offload lands in this order, and no step may advertise a format
an earlier step cannot composite:

1. **optics-gfx: multi-plane import and YCbCr sampling.**
   `VK_KHR_sampler_ycbcr_conversion` with immutable samplers for the
   disjoint or single-object multi-plane layouts the import exposes.
   Encoding (BT.601 / BT.709 / BT.2020) and range (limited / full) are
   supplied per image. This is an optics release.
2. **Tessera adopts that optics release.** This crosses the optics
   v0.0.90/v0.0.91 breaking changes (the facade retired, optics-motion folded
   into optics-ui), so it is its own migration commit.
3. **Multi-plane buffers end to end.** `linux-dmabuf` accepts planes 0–3.
   `SurfaceDmabuf` carries up to four planes, the KMS import builds a
   multi-plane framebuffer (`AddFB2` with per-plane handles, pitches, and
   offsets), and the renderer imports through step 1.
4. **Advertise YUV only where composition proves it.** A YUV fourcc and
   modifier enters the main `linux-dmabuf` tranche only when the renderer
   reports it importable. It enters a scanout tranche only when an overlay
   plane also lists it.
5. **Overlay programming.** Plane `COLOR_ENCODING` and `COLOR_RANGE` follow
   the surface's `wp_color_management_v1` description, or the
   BT.709/limited default for untagged video. A plane lacking either
   property, or lacking the needed value, rejects the candidate before
   `TEST_ONLY`. The rejection memo (ADR-0270) covers driver refusals.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-171] No Format Is Advertised Without a Composition Path.` A
  fourcc/modifier pair appears in a `linux-dmabuf` main tranche only when the
  renderer can import and sample it, and in a scanout tranche only when that
  is also true. **Enforcement:** the dma-buf feedback table is built from the
  renderer's importable set (existing `new_with_render_caps` tests). Step 4
  adds a YUV-specific test.

## Rejected Alternatives & Negative Knowledge

### Advertise YUV only in the scanout tranche
- **Why considered**: Clients that choose the scanout tranche get the
  overlay, and the main tranche stays RGB.
- **Why rejected**: Scanout tranches are a hint, not a guarantee. The window
  can stop being a candidate at any time: it gets covered, chrome overlaps
  it, the output becomes a mirror, the session is captured, or `TEST_ONLY`
  is refused. The buffer must then composite, or it vanishes.

### Convert YUV to RGB on the CPU for the fallback
- **Why rejected**: Full-rate video makes a per-frame CPU conversion slower
  than the GPU path it replaces. It also breaks the zero-copy contract every
  dma-buf path relies on.

## Consequences

### Positive
- Windowed video can reach overlay planes without a GPU conversion, and a
  missing composition path can never make a window disappear.

### Negative / Trade-offs
- The feature waits on an optics release and a breaking optics upgrade.
- Until then, YUV video clients render RGB for Tessera, which costs them a
  conversion on their side.
