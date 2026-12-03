---
id: ADR-0274
title: "Per-output color pipelines"
status: accepted
date: 2026-11-28
scope: desktop/output, platform/drm, runtime/output_target, wayland/color_management, composite/presentation
superseded_by: null
negative_knowledge: true
---

# 0274. Per-Output Color Pipelines

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Amends: [ADR-0129](0129-color-management.md) (the uniform framebuffer
  encoding becomes the common floor of per-output pipelines, and then
  per-output end to end)
- Related: [ADR-0247](0247-per-output-render-targets.md) (per-output targets)

---

## Context and Problem Statement

ADR-0129 chose one pixel encoding for the whole session, because one shared
framebuffer fed every CRTC. HDR or deep color engaged only when *every*
output opted in and proved support, so a single SDR monitor next to an HDR
panel kept the HDR panel at 8-bit SDR. Per-output render targets
(ADR-0247) removed the structural reason. Each CRTC now scans its own
mode-sized target, which can be written in its own encoding.

The session assumption still runs through every layer:

- the backend's mode decision;
- the primary-plane format tried during output assignment;
- the surface creation color options;
- one HDR metadata blob;
- `Colorspace` / `HDR_OUTPUT_METADATA` / `max bpc` written from the session
  mode in every commit;
- each target's `color_pipeline` copied from the session;
- one `wp_color_management_v1` output description for every `wl_output`.

## Decision Drivers

- An HDR panel should run HDR whatever its neighbours are.
- Union composition (capture, streams, lock, freeze) still needs one
  encoding for its single image.
- Each slice must leave single-output and uniform setups unchanged.

## Decision Outcome

Each output resolves its own pipeline, and every consumer moves from the
session value to the output's value. The work lands in this order:

1. **Resolution (implemented).** `ColorPipeline::for_output(policy, caps)`
   returns HDR when the policy opts in and EDID proves ST 2084, and deep
   color when the policy opts into deep color *or* HDR, because HDR always
   implies a 10-bit container. Otherwise it returns SDR.
   `ColorPipeline::shared_floor` is the common floor, and the backend's
   session mode is now that floor. One behavior change follows: an
   `hdr = true` output without `deep_color = true` no longer drags a mixed
   session below deep color.
2. **Per-output plane formats (implemented, as a post-assignment upgrade).**
   Output assignment and the union framebuffer stay at the floor exactly as
   before, so every display still lights up through the same search.
   Afterwards `output_color_upgrade` raises an output to its own pipeline
   when three things hold:
   - the output asks for more than the floor;
   - it neither is a mirror nor feeds one, because mirror blits assume one
     encoding;
   - its *assigned* primary plane lists a 10-bit candidate format with
     modifiers.

   If its plane cannot, only that output stays at the floor.
3. **Per-output targets (implemented).** `create_render_target(.., output)`
   creates an upgraded output's target in its own pipeline, using the
   modifiers its plane scans in that format. `Host::output_color_pipeline`
   reports the pipeline, `OutputTarget::color_pipeline` carries it, and a
   changed pipeline recreates the target. Union frames are imported tagged
   with the floor's color space, so blitting them into a higher-pipeline
   target relies on the canvas's color conversion. That is unverified on
   hardware.
4. **Per-output KMS signaling (implemented).** On a mode-sized target commit,
   and on a direct client commit, `Colorspace`, `HDR_OUTPUT_METADATA`, and
   `max bpc` come from the output's own pipeline. On a composited
   union-layout commit they come from the floor, because the union image is
   floor-encoded. Each HDR output allocates its own CTA-861.3
   `HDR_OUTPUT_METADATA` property blob from its EDID luminance capabilities and
   configured `sdr_white_nits` (preserved across unchanged hotplugs and
   destroyed with the output's other blobs), and its target surface receives
   that output's own `SurfaceHdr::sdr_white_nits`.
5. **Protocol (implemented).** `Server::set_output_color_pipelines`
   receives each physical output's pipeline from the backend.
   - `wp_color_management_output_v1` describes the connector of the
     `wl_output` it was created for.
   - A surface's preferred description follows its window's human output.
   - Unknown connectors use the session floor.
   - Each pipeline variant has one stable description identity.
   - A change broadcasts `image_description_changed` / `preferred_changed`.
6. **Bypass planners (implemented).** Direct scanout accepts a client buffer
   only when `scanout_color_matches` its target output's pipeline:
   - untagged or sRGB on SDR and deep color;
   - BT.2020 PQ on HDR;
   - never ICC.

   Anything else reports `color-mismatch` and composites with conversion.
   This also fixes uniform sessions, where an untagged client on an all-HDR
   session (or a P3-tagged client on SDR) used to scan out with the wrong
   signaling. Overlay offload already refuses color-managed candidates
   (ADR-0235).
7. **Union frames on mixed sessions (implemented and canvas-verified).**
   Capture, lock, and freeze frames are composed at the floor. When blitted
   into an upgraded HDR target, the optics canvas decodes the sRGB-tagged union
   image into linear scRGB working space and encodes to BT.2020 PQ at the
   target output's `sdr_white_nits` (verified on headless Vulkan in
   `test_inv_arch_170_union_srgb_blit_into_hdr_target_encodes_pq_at_output_white`).

### Invariants & Behavioral Boundaries

- `[INV-ARCH-170] Color Pipelines Resolve Per Output.` Every output's
  pipeline comes from its own policy and EDID. Anything shared is the common
  floor of those pipelines, never a session-wide opt-in rule.
  **Enforcement:**
  `test_inv_arch_170_each_output_resolves_its_own_color_pipeline`,
  `test_inv_arch_170_a_shared_framebuffer_runs_the_common_floor`,
  `test_inv_arch_170_an_output_runs_above_the_floor_only_when_its_plane_can`,
  `test_inv_arch_170_hdr_white_level_and_metadata_are_per_output`,
  `test_inv_arch_170_union_srgb_blit_into_hdr_target_encodes_pq_at_output_white`,
  `test_inv_arch_170_each_output_describes_its_own_pipeline`, and
  `test_inv_arch_170_scanout_requires_the_output_pipelines_encoding`.

## Rejected Alternatives & Negative Knowledge

### Keep the uniform encoding and tone-map SDR outputs from an HDR framebuffer
- **Why considered**: One framebuffer, one encoding, no per-target work.
- **Why rejected**: Every SDR output would pay a per-frame tone-map, and
  union scanout of a PQ framebuffer on an SDR CRTC is wrong without it.
  Per-output targets already exist, so encoding per target is cheaper and
  exact.

### Promote the union image to the highest pipeline
- **Why rejected**: Capture and streams consumers expect sRGB 8-bit by
  default. Raising the union to PQ would push a conversion onto every
  consumer and every SDR output in union mode.

## Consequences

### Positive
- Slice 1 already removes the "HDR opt-in without deep_color" downgrade in
  mixed sessions.
- The later slices make mixed HDR + SDR desktops correct without changing
  uniform setups.

### Negative / Trade-offs
- Signaling follows the pixels. A mode-sized target or a direct client buffer
  (admitted only in its output's encoding) signals the output's own
  pipeline. Only the union framebuffer signals the floor.
- Validation needs an HDR panel next to an SDR one; unit tests cover the
  resolution, not the pixels.
