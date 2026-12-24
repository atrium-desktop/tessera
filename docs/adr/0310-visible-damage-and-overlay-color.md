---
id: ADR-0310
title: "Visible desktop damage and overlay color matching"
status: accepted
date: 2026-12-12
scope: composite/presentation, runtime, wayland/scene, platform/drm
superseded_by: null
negative_knowledge: true
---

# 0310. Visible Desktop Damage and Overlay Color Matching

- Status: Accepted
- Date: 2026-12-12
- Deciders: Tessera Maintainers
- Amends: [ADR-0270](0270-scaled-and-cropped-overlay-candidates-and-kernel-rejection-memo.md)
  (a matching parametric RGB description can qualify for overlay)
- Related: [ADR-0274](0274-per-output-color-pipelines.md),
  [ADR-0275](0275-yuv-overlay-offload-requires-a-sampleable-composition-fallback.md),
  [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md)

---

## Context and Problem Statement

A fullscreen player can scan out directly. Covering most of that player
with an opaque terminal makes the scene require composition on hardware
whose Primary plane is fixed below all overlays. Whole-window culling leaves
the player visible. Its full-buffer updates can make the compositor repair
nearly six million pixels per frame on a 3072 × 1920 display even when only
a thin border of video remains visible.

## Decision Drivers

Preserve client buffer contents, damage history, output color and refresh
cadence. Keep the work bounded for fragmented or untrusted client regions.
Measure the current delta and the cost of reusing an older image separately.

## Decision Outcome

1. Wayland owns format and alpha facts. The runtime supplies ordinary desktop
   paint order for the same SHM and DMA-BUF snapshots as damage assessment.
   `DesktopOcclusion` derives one guaranteed interior per cover. A declared
   region is clipped to the surface before translation. Keep a one-logical-pixel
   guard at filtered edges. Never bridge gaps between opaque islands.
   Both texture caches keep pixels in buffer coordinates. The shared
   `surface_draw::Texture` resolves the same `SurfacePlacement` used for
   damage and transforms the draw, viewport UVs and clip together. The
   reference CPU rotation is test-only. A fragmented declaration yields
   at most one opaque draw and four blended pieces.
2. `ClientDamageTracker::assess_scene` subtracts higher opaque interiors only
   from stable content deltas. Changes in rank, coverage or placement damage
   both old and new footprints. Keep texture upload, preview and plane update
   accounting independent. Optics still owns per-image repair history.
3. `FramePixels` sums the current damage, acquired image repair and target
   areas over the existing telemetry window. Plane-only updates have no
   acquired render target. The physical delta supplied to the ring includes
   any startup baseline or output rotation. An acquired canvas pass with an
   empty repair scope covers the entire target. The optional visibility trace
   reports logical area
   before and after subtraction for each stable composited surface.
4. The compositor checks output color and eligibility. The runtime borrows
   the DRM inventory and searches the output's planes for compatible format,
   modifier and acquire-fence handling on a single plane. Skip underlay work
   when no available output allows it. DRM retains plane handles, atomic
   validation of the complete set, commits and fallback.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-129]` permits matching RGB primaries and transfer, including
  explicitly tagged sRGB. Untagged RGB defaults to sRGB. ICC, mismatched
  encodings and YUV without proven matrix and range programming composite.
  Enforced by `test_inv_arch_129_overlay_matches_direct_and_underlay_color_policy`
  and `bypass_requires_opaque_rgb_without_unproven_plane_conversion`.
- Unknown order, offload or an unsupported scene leaves damage intact.
  A stack larger than the damage budget disables subtraction. A split over
  budget retains the unsplit rectangle and the remaining work. See
  `subtraction_never_drops_a_visible_pixel`.

## Consequences

### Positive

The ordinary desktop can skip rendering hidden updates or restrict clear,
draw and output encoding to exposed regions. When the foreground moves or
fades the previously hidden content becomes visible immediately.

### Negative / Trade-offs

A bounded stack walk and extra scissors cost CPU time. Selecting only one
opaque rectangle per layer can leave optimization opportunities unused.
Image history, independent shell changes and effects may expand repaint.
Pixel counts alone cannot predict power consumption or GPU utilization.

## Rejected Alternatives & Negative Knowledge

- Forcing an overlay above an occluding window would change stacking. A
  fixed Primary at z=0 cannot be raised to make space for an underlay.
- Clipping the source upload can leave stale content after exposure.
  Merging the exposed border into its bounding box restores full-screen work.
- Lowering compositor precision or display refresh affects unrelated workloads.
  Preserve linear blending and output encoding. Compare their cost with
  identical cached images and different repair scopes before changing formats.

## Verification

Run `cargo nextest run -p tessera-composite -E 'test(occlusion)'` to compare repaired
images against full redraws during movement and alpha changes. It also
compares all eight buffer transforms with a CPU reference and checks that a
skipped hidden update is visible on exposure without a new commit. The optional
`cargo nextest run -p tessera-composite --run-ignored only --no-capture -E 'test(perf_suite::measure_standard_composition_matrix)'`
compares warmed, cached offscreen draws across the canonical scenarios (including
`covered_video_4k`). It excludes video decode, repeated
uploads, readback and KMS. For live validation, use the
[frame counters](../dev/internals/observability.md) and
[KMS procedure](../how-to/kms-overlay-validation.md).
