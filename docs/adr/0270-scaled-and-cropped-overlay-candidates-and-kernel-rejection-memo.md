---
id: ADR-0270
title: "Scaled and cropped overlay candidates, proven by TEST_ONLY, with a kernel-rejection memo"
status: accepted
date: 2026-11-28
scope: primitives/geometry, composite/presentation, platform/drm, runtime/scanout
superseded_by: null
negative_knowledge: true
---

# 0270. Scaled and Cropped Overlay Candidates, Proven by `TEST_ONLY`, With a Kernel-Rejection Memo

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Amended by: [ADR-0310](0310-visible-damage-and-overlay-color.md) — matching parametric RGB descriptions can qualify for overlay.
- Amends: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md)
  (`[INV-ARCH-129]` no longer requires identity geometry: a `wp_viewport`
  crop or scale is a candidate when plane `SRC_*`/`CRTC_*` can express it),
  [ADR-0268](0268-per-output-overlay-offload-and-overlay-only-commits.md)
  (overlay commits program the derived source rectangle, and refused
  configurations are remembered instead of retried every frame)

---

## Context and Problem Statement

ADR-0235 accepted only candidates whose buffer was exactly the physical
target size, with no viewport and a normal transform. KMS planes can do more:
`SRC_X/SRC_Y/SRC_W/SRC_H` select a 16.16 fixed-point buffer rectangle, and
`CRTC_W/CRTC_H` may differ from it, in which case the plane scales. Video
players commonly render a fixed-size buffer into a window of a different size,
or crop letterbox bars through `wp_viewport`. On a fractionally scaled output,
even a client that draws at logical size presents a buffer that composition
scales. All of these were rejected as `not-identity-mapped`.

Scaling support is not discoverable from KMS properties: whether a plane can
scale, and by how much, is driver and format specific (some planes cannot
scale at all; others limit the down-scale ratio). Only a `TEST_ONLY` commit
answers it. Today a refused commit deactivates the overlay and forces a full
repaint, and nothing stops the next frame from planning the same candidate
again. With scaling allowed, a driver that refuses a ratio would cost a failed
commit plus a full Primary repaint on every frame of a video.

## Decision Drivers

- Offload must stay pixel-equivalent in geometry to composition: the plane
  must show the same buffer region in the same output rectangle.
- Plan / Prove / Present stays intact: the planner never guesses hardware
  limits, and nothing bypasses composition without a complete-set `TEST_ONLY`.
- A refused proof must cost at most one attempt per distinct configuration.

## Considered Options

- **Option 1**: Derive a plane source rectangle from the surface's geometry,
  accept any crop or scale it can express, prove scaling with `TEST_ONLY`, and
  remember refused configurations.
- **Option 2**: Keep identity mapping only.
- **Option 3**: Accept scaling only within ratio limits hardcoded per driver.

## Decision Outcome

Chosen option: Option 1.

1. **One pure mapping.** `SurfaceGeometry::scanout_source` (tessera-primitives)
   returns the raw buffer rectangle a plane must sample, as a 16.16
   `ScanoutSource`: the whole buffer without a viewport, or the `wp_viewport`
   source multiplied by `buffer_scale`. It returns `None` for a non-normal
   buffer transform (plane rotation is not programmed yet), an empty or
   out-of-buffer source, or any transition deformation.
2. **The destination is the composited rect.** The runtime offers a candidate
   only when `SurfacePlacement::resolve(..).rect()` equals the window rect the
   planner checks for chrome, cursor, and output containment. This rules out
   CSD offsets and other cases where the plane would land somewhere other
   than where composition draws. `OverlaySurfaceFacts::source` replaces
   `identity_mapped`, and the rejection is renamed `unsupported-mapping`.
3. **The backend programs it.** `probe_overlay`, `import_overlay_scanout`, and
   every overlay commit derive the same `ScanoutSource` from the live frame and
   write it to `SRC_*`. `CRTC_*` is the output-local physical target. The
   former `buffer size == target size` precondition is gone. An in-place
   viewport change on the same placement goes through the overlay-only commit,
   which reprograms `SRC_*` and runs its own `TEST_ONLY`.
4. **Refusals are remembered.** `OverlayProofKey` captures everything the
   kernel judged: window, output, format, modifier, buffer size, source,
   target, and zpos. A refused audit probe or complete-set overlay commit
   records its key in a single-entry `OverlayRejectionMemo`, and the planner
   rejects that exact key with `kms-rejected` before offering it again. Any
   change to the key gets one fresh attempt. An output topology, mode, or
   scale change clears the memo. Refusals from the overlay-only swap are *not*
   recorded: that path also reports transient placement mismatches, and the
   full path that follows produces the real verdict.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-129] Overlay Content Is Opaque, Plane-Expressible, and
  Color-Expressible.` (Amended from "identity-mapped".) Translucent,
  color-managed, and transformed candidates are rejected. A cropped or scaled
  candidate is accepted only when `scanout_source` expresses its buffer
  mapping and its composited rect equals the overlay target.
  **Enforcement:**
  `test_inv_arch_129_overlay_rejects_translucent_unmappable_or_color_managed`,
  the `scanout_source` unit tests, and the accepted-plan `proptest`.
- `[INV-ARCH-163] Plane Scaling Is Proven, Not Assumed.` The planner never
  decides whether a plane can scale. A scaled or cropped candidate reaches the
  complete-set `TEST_ONLY` with `SRC_*` set to its 16.16 buffer source and
  `CRTC_*` to its target; a refusal falls back to composition.
  **Enforcement:** `test_inv_arch_163_scaled_or_cropped_source_reaches_test_only`
  and `test_inv_arch_163_overlay_request_programs_cropped_source_onto_scaled_target`.
- `[INV-ARCH-164] A Refused Overlay Configuration Is Not Retried Unchanged.`
  After the kernel refuses a configuration, the planner rejects the identical
  `OverlayProofKey` until the key changes or the output configuration does.
  **Enforcement:** `test_inv_arch_164_kernel_rejected_configuration_is_not_retried`.

## Rejected Alternatives & Negative Knowledge

### Option 2: Keep identity mapping only
- **Why considered**: Identity mapping never depends on the hardware scaler.
- **Why rejected**: It excludes the main windowed video workloads and every
  candidate on a fractionally scaled output, where composition itself scales.

### Option 3: Hardcode per-driver scaling limits in the planner
- **Why considered**: It would avoid the occasional refused proof.
- **Why rejected**: The limits depend on driver, generation, plane, format,
  and modifier, and change across kernels. A table in the pure planner would
  be wrong somewhere and would duplicate the kernel's authority. `TEST_ONLY`
  plus the memo bounds the cost of asking to one proof per configuration.

### Do not memoize overlay-only refusals
- `present_overlay_only` returns `ScanoutUnsupported` when the requested
  placement no longer matches the live overlay, which is a transient state,
  not a hardware verdict. Remembering it would block a valid candidate until
  its key changed.

## Consequences

### Positive
- Windowed video with a crop, a fixed-size buffer in a resized window, and
  candidates on fractionally scaled outputs can reach the overlay plane.
- A driver that refuses a ratio costs one fallback, not one per frame.

### Negative / Trade-offs
- A hardware scaler's filter can differ slightly from the GPU's bilinear
  sampling, so a scaled overlay is geometry-equivalent but not guaranteed
  bit-identical to composition. Identity-mapped candidates are unaffected.
- The memo holds one key. A scene alternating between two refused
  configurations would retry each alternation; no such workload is known.
- Plane rotation and reflection (`rotation` property) remain unprogrammed;
  transformed buffers still composite.
