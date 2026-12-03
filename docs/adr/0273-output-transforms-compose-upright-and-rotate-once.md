---
id: ADR-0273
title: "Output transforms compose upright and rotate once into the framebuffer"
status: accepted
date: 2026-11-28
scope: desktop/output, primitives/geometry, runtime/output_target, composite/presentation, platform/drm, input, cursor
superseded_by: null
negative_knowledge: true
---

# 0273. Output Transforms Compose Upright and Rotate Once Into the Framebuffer

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Related: [ADR-0247](0247-per-output-render-targets.md) (per-output targets),
  [ADR-0246](0246-mirror-scaling-falls-back-to-a-compositor-target.md) (mirror
  blit), [ADR-0014](0014-buffer-transform-and-viewport-crop.md) (buffer
  transform)

---

## Context and Problem Statement

`[[output]] transform` (90°/180°/270° and flipped variants) has been parsed
and validated since the per-output policy landed, but nothing applies it.
`OutputGeometry::transform` is always `Normal`. A rotated panel (a portrait
monitor, a tablet, or a mounted display) therefore shows a sideways desktop.

Applying it touches every layer that maps between the global logical layout
and device pixels:

- composition (scene, chrome, backdrop blur, shadow filters);
- damage, including `FB_DAMAGE_CLIPS`;
- the hardware cursor position and sprite;
- absolute input (touch, tablet);
- capture and streams;
- mirrors;
- the direct-scanout and overlay planners.

## Decision Drivers

- One mapping, shared by every layer, so damage, input, and pixels cannot
  disagree.
- Effects and chrome were built for an axis-aligned, upright target and must
  not be rewritten per transform.
- Untransformed outputs keep their current cost exactly.
- Bypassing composition must stay correct: direct scanout and overlay only
  when the client's pixels already match the framebuffer orientation.

## Considered Options

- **Option 1**: Compose each transformed output upright into an offscreen
  target, then one transformed blit into the framebuffer, reusing the mirror
  pipeline's source-target blit.
- **Option 2**: Push a root rotation onto the output canvas and compose
  directly into the framebuffer.
- **Option 3**: Program the KMS plane `rotation` property on Primary.

## Decision Outcome

Chosen option: Option 1.

### One mapping

The framebuffer relates to the upright, scaled output exactly as a raw
client buffer relates to its surface under `wl_surface.set_buffer_transform`
with the same transform. A client that renders with `buffer_transform` equal
to the output transform produces framebuffer-oriented pixels. Output and
buffer conventions therefore share `Transform::map_surface_point_to_buffer`
and its inverse. `OutputGeometry` exposes the derived mappings:

- `upright_size` (mode with axes swapped for 90°/270°);
- `logical_point_to_physical` and `physical_point_to_logical`;
- `logical_rect_to_physical` (outward rounding, clamped, never loses an edge
  pixel).

Every layer below uses these and nothing else.

### Integration (in this order; each slice keeps untransformed outputs bit-identical)

All five items are implemented. Steps 3-5 landed first as no-ops behind
`Normal`, and the composition step switched transforms on. The order of the
list below is the dependency order, not the landing order.

1. **Geometry and protocol.** The server applies the policy transform to
   `OutputGeometry`. Logical size then swaps for 90°/270°, and `wl_output`
   advertises the transform so clients may pre-rotate.
2. **Composition.**
   - **When a transform applies.** Under the DRM backend, `[[output]] transform`
     reaches geometry only for an extended output that no mirror copies
     (`applied_output_transform`, shared by the server and the backend). The
     runtime declares support with `Server::set_output_transforms_supported`.
     Mirrors, mirror sources, and the nested backend stay `Normal` and log why.
   - **Layout.** The backend lays such an output out at its upright size in
     the shared framebuffer, with a full-mode destination, so union
     composition, capture, streams, and damage are upright by construction.
   - **Per-output render.** The target composes the scene into a retained
     `UprightComposition` image, repainting only this frame's upright damage,
     or everything after a reset. It then draws that image once under
     `Transform::surface_to_buffer_matrix` into the mode-sized target,
     covering the scanout slot's repaint history. Damage handed to gfx is the
     upright damage rotated for the target.
   - **Union frames.** Capture, lock, and freeze frames draw the output's
     upright union slice under the same matrix.
   - **Limits.** The 3D model wallpaper draws into a frame's own target, so a
     transformed output shows the 2D background. When per-output targets cannot
     be allocated and the session falls back to union scanout, the runtime
     refuses output transforms with a warning diagnostic and resets the server
     and host back to `Normal` so geometry, input, and pixels never diverge.
3. **Cursor.** Hardware cursors stay active on transformed outputs: the runtime
   computes per-output CRTC-local physical positions through
   `OutputGeometry::logical_point_to_physical`, and the DRM backend rotates the
   small BGRA sprite and hotspot on upload (caching one dumb buffer per
   distinct transform). When hardware cursor planes are unavailable, the
   composited cursor draws in logical space and remains correct under every
   transform.
4. **Absolute input.** Device-bound touch and tablet positions are mapped
   by the DRM backend (`map_absolute_to_content`). After the existing
   mirror-letterbox inset (ADR-0245), the panel-oriented fraction rotates
   into upright space through the same buffer-transform map as
   `physical_point_to_logical`. The runtime pushes each output's *applied*
   transform with `Host::set_output_transforms` on every output change, so
   input rotates exactly when composition does.
5. **Bypass planners.** `ScanoutSceneFacts::output_transform` carries the
   target output's transform into `evaluate_surface`. Direct scanout
   requires `buffer_transform == output_transform` and a raw buffer equal to
   the unrotated mode, and a full-buffer `wp_viewport` source is checked in
   post-transform space. The backend scans the raw buffer unmodified, which
   is exactly framebuffer orientation for such a client. On a normal output
   nothing changes. Overlay offload treats a transformed output as
   `unsupported-mapping` until the overlay source mapping (ADR-0270)
   composes with the output transform under `TEST_ONLY`.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-169] One Logical↔Physical Mapping Per Output.` Every
  output-space conversion (damage, cursor, absolute input, bypass planning)
  goes through the `OutputGeometry` mappings. They round-trip for all eight
  transforms and every scale, and damage mapping never loses an edge pixel.
  **Enforcement:**
  `test_inv_arch_169_points_round_trip_for_every_transform_and_scale`,
  `test_inv_arch_169_known_corners_follow_wayland_output_transform`, and
  `test_inv_arch_169_damage_rects_cover_their_mapped_points_without_loss`,
  `test_inv_arch_169_any_transformed_physical_output_is_detected` (the
  composited-cursor switch), and
  `test_inv_arch_169_absolute_input_agrees_with_the_output_mapping` (all
  eight transforms against `physical_point_to_logical`), and
  `test_inv_arch_169_transformed_outputs_scan_out_only_pre_rotated_buffers`,
  `test_inv_arch_169_matrix_equals_the_point_map_for_every_transform`,
  `test_inv_arch_169_rotated_target_damage_matches_the_output_mapping`,
  `test_inv_arch_169_rotated_cursor_sprite_and_hotspot_agree_with_output_mapping`, and
  `test_inv_arch_169_transforms_apply_only_to_unmirrored_extended_outputs`.

## Rejected Alternatives & Negative Knowledge

### Option 2: A root rotation on the output canvas
- **Why considered**: It saves one full-output copy per frame on rotated
  outputs.
- **Why rejected**: Backdrop materials sample the target behind them, shadow
  filters and chrome compute axis-aligned device rects, and damage scissors
  are device-space. Each would need its own transform awareness, and a single
  missed case shows as torn or misplaced pixels only on rotated panels. The
  copy is paid only by transformed outputs and can later be removed per
  feature once each is transform-aware.

### Option 3: KMS plane `rotation` on Primary
- **Why considered**: Zero GPU cost.
- **Why rejected**: Most primary planes support at most 0° and 180°, and
  support varies by format and modifier. Reflection and 90°/270° are rare. It
  remains an optional fast path to prove with `TEST_ONLY`, never the
  baseline.

### Do not rotate the hardware cursor plane
- Cursor planes rarely expose `rotation`. Rotating the small sprite on upload
  is exact and universal.

## Consequences

### Positive
- Portrait and mounted displays become usable, with damage, input, and
  cursor agreeing by construction.
- Untransformed outputs are unaffected.

### Negative / Trade-offs
- A transformed output pays one full-output blit per presented frame until
  the composition path becomes transform-aware.
- Overlay offload is unavailable on transformed outputs in the first
  iteration; direct scanout needs a client that pre-rotates.
- Visual validation needs a real rotated DRM output. Unit tests cover the
  mappings, the matrix, and the damage, not the pixels.
- Mirrors and mirror sources cannot be transformed yet.
