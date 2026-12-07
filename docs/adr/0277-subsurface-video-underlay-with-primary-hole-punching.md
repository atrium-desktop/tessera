---
id: ADR-0277
title: "Subsurface video underlay with Primary hole-punching"
status: accepted
date: 2026-11-28
scope: composite/presentation, composite/renderer, platform/drm, runtime/scanout, runtime/output_target
superseded_by: null
negative_knowledge: true
---

# 0277. Subsurface Video Underlay With Primary Hole-Punching

- Status: Accepted
- Date: 2026-11-28
- Amended by: [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md)
- Deciders: Tessera Maintainers
- Related: [ADR-0234](0234-output-layers-are-plane-allocation-contracts-not-scene-layers.md),
  [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md),
  [ADR-0268](0268-per-output-overlay-offload-and-overlay-only-commits.md),
  [ADR-0270](0270-scaled-and-cropped-overlay-candidates-and-kernel-rejection-memo.md),
  [ADR-0271](0271-content-type-hints-connector-content-type-and-screensaver-inhibit-bridge.md),
  [ADR-0274](0274-per-output-color-pipelines.md),
  [ADR-0275](0275-yuv-overlay-offload-requires-a-sampleable-composition-fallback.md)

---

## Context and Problem Statement

Overlay offload accepts one topmost, single-surface window. Real video
clients rarely look like that. A browser `<video>`, or a player using
`mpv --vo=dmabuf-wayland`, puts the frames on a subsurface and draws
controls, subtitles, and chrome above it in the parent or in sibling
surfaces. The planner rejects these as `not-single-surface`. Video can also
sit below other windows, which rules out a plane above Primary.

KMS can place a plane *below* Primary (an underlay) when `zpos` ranges allow
it. Primary is then made transparent where the video should show. Every
pixel above the video still composites normally into Primary, and the
underlay only needs to be opaque inside its own rect.

## Decision Drivers

- Composited pixels above the video stay exactly as they are today.
- The video's in-place frame updates take the zero-GPU overlay-only path
  (ADR-0268) whenever Primary's hole is unchanged.
- Plan / Prove / Present stays intact: the complete plane set, including
  Primary's alpha blending and `zpos` ordering below Primary, is proven by
  `TEST_ONLY` before anything bypasses composition.
- RGB underlays ship immediately without blocking on YUV / Optics
  multi-plane support (ADR-0275); YUV plugs into the exact same pipeline once
  ADR-0275 lands.
- Backdrop-sampling glass/blur materials above a video must never sample a
  transparent hole.
- Switching Primary between opaque (`XRGB`) and alpha (`ARGB`) formats must
  not reallocate GPU targets or trigger a modeset.

## Decision Outcome

1. **Candidate and dual-channel engagement policy.**
   One opaque dma-buf *subsurface* per output whose composited placement the
   plane can express (ADR-0270) and whose color encoding matches the output's
   pipeline (`scanout_color_matches`, ADR-0274). Its window may have sibling
   or parent surfaces above it, and other windows may partially cover it.
   Only the candidate subsurface itself must be opaque inside its rect.

   To avoid forcing an alpha Primary on static subsurfaces while covering
   browsers that omit `wp_content_type_v1`, engagement uses a pure dual-channel
   policy (`UnderlayActivityTracker` in `tessera-composite::presentation`):
   - **Fast path (immediate):** the subsurface or its owning window declares
     `ContentType::Video` (ADR-0271), or carries a YUV fourcc (once ADR-0275
     lands).
   - **Hysteresis path (untagged RGB subsurface):** engages once the
     subsurface sustains in-place buffer updates (unchanged geometry/crop) at
     `>= 15 fps` for `>= 500 ms`, and disengages cleanly after `1500 ms`
     without a buffer update or on any geometry/clip instability.

2. **Glass / backdrop-blur veto.**
   Any chrome or window backdrop-blur region intersecting the candidate's
   composited rect vetoes underlay (`backdrop-overlap`). Pure alpha-blended
   surfaces (subtitles, player controls, shadows, overlapping opaque/translucent
   windows) remain eligible because they do not sample Primary's pixels below
   themselves.

3. **Plane facts and zero-reallocation Primary alpha switching.**
   - An overlay plane whose `zpos` range admits a value strictly below
     Primary's `zpos` (with Primary programmable at a higher `zpos`, or fixed
     Primary `zpos` strictly above the overlay's minimum `zpos`).
   - Primary must list the alpha twin of the active target format
     (`ARGB8888` for `XRGB8888`, `ABGR8888` for `XBGR8888`, `ABGR2101010` for
     `XBGR2101010`, `ARGB2101010` for `XRGB2101010`) with the target's active
     modifier, and either expose `pixel blend mode` = `"Pre-multiplied"` or
     omit the property (premultiplied is the KMS default).
   - Because Tessera's render targets are already 32-bit `BGRA8`/`RGB10A2`
     buffers with a real alpha channel, Primary switches between opaque and
     alpha scanning by caching an alpha-fourcc DRM framebuffer handle against
     the *same* exported dma-buf — zero GPU reallocation and zero modeset.
   - The backend discovers Primary's alpha formats/modifiers and
     `pixel blend mode` alongside `zpos`/`alpha` in
     `crates/tessera-platform/src/drm/planes.rs`.

4. **Hole-punching and damage parity.**
   When the underlay is active and proven, the renderer clears the
   candidate's rect to transparent `(0, 0, 0, 0)` (with `BlendMode::Src` /
   clear semantics, never `SrcOver`) at the candidate's exact z-order instead
   of drawing the subsurface. Everything above it (parent chrome, subtitles,
   controls, shadows, overlapping windows) then draws normally over the hole.
   Hole appearance, disappearance, or geometry change damages Primary for the
   union of old and new hole rects.

5. **Overlay-only fast path and fail-closed fallback.**
   A new buffer on the active underlay subsurface, with no Primary damage and
   an unchanged hole rect, commits only the underlay plane (reusing ADR-0268's
   overlay-only commit path). A refused `TEST_ONLY`, unsupported Primary alpha
   format, backdrop-blur intersection, translucent candidate, or any blocking
   scene fact (capture, lock, overview, transition) composites the subsurface
   normally with an opaque Primary (`XRGB`) and no hole. The rejection memo
   (ADR-0270) bounds driver refusals.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-172] Primary Holes Exist Only Behind a Proven Underlay.`
  Primary scans an alpha format and contains transparent hole pixels only in
  a frame whose complete plane set — with the underlay `zpos < primary zpos`
  and premultiplied Primary blending — passed `TEST_ONLY`, and never while any
  backdrop-blur region overlaps the candidate. Every composited fallback frame
  uses an opaque Primary with the hole repainted.
  **Enforcement:**
  `test_inv_arch_172_underlay_activity_fast_path_and_hysteresis`,
  `test_inv_arch_172_underlay_planner_enforces_backdrop_color_and_plane_contracts`,
  `test_inv_arch_172_primary_alpha_fourcc_and_underlay_zpos_contract`,
  `test_inv_arch_172_opaque_and_alpha_fourcc_of_one_dmabuf_coexist`, and
  `test_inv_arch_172_hole_punch_clears_underlay_rect_and_composites_above`.

- **Per-output targets are mandatory.** Hole punching happens in the
  per-output mode-sized target, so an underlay never activates while the
  session is on the union-scanout fallback. That keeps the alpha Primary and
  the hole provably 1:1 with the CRTC.
- **Underlay-only commits keep the kernel state latched.** Primary's alpha
  framebuffer, premultiplied blending, and relative `zpos` are programmed by the
  last composited commit and stay sticky in KMS while subsequent frames commit
  only the underlay plane.

## Rejected Alternatives & Negative Knowledge

### Wait for YUV (ADR-0275) before shipping underlay
- **Why rejected**: Underlay's hard invariants (zpos ordering, zero-copy
  `XRGB`/`ARGB` FB switching, z-order hole punching, backdrop-blur veto,
  hole damage tracking, and overlay-only commits) are format-independent.
  Shipping RGB underlay immediately unblocks browser/video subsurface offload
  and lets YUV drop in cleanly later.

### Gate solely on `wp_content_type_v1 == video`
- **Why rejected**: Many real browsers and players omit `wp_content_type_v1`.
  The dual-channel policy gives immediate engagement to compliant clients and
  bounded hysteresis to untagged video without keeping Primary in alpha mode
  on static UI subsurfaces.

### Overlay above Primary with controls also on planes
- **Why rejected**: Controls and subtitles are translucent and numerous.
  Each would need a plane, and the plane count is small and not portable.

### Punch the hole on an opaque XRGB Primary
- **Why rejected**: Without an alpha channel and premultiplied blending,
  Primary cannot let a lower plane show through. The pixels would be black,
  not video.

## Consequences

### Positive
- Browser and player subsurface video with controls, subtitles, and
  overlapping windows reaches a hardware plane while taking zero-GPU
  underlay-only commits on steady playback.
- Zero GPU target reallocation when toggling Primary between `XRGB` and
  `ARGB` for underlay.
- Glass/blur chrome remains artifact-free through explicit backdrop-overlap
  vetoing.

### Negative / Trade-offs
- Primary alpha scanning disables some display-engine opaque-only compression
  while an underlay is active; hysteresis ensures Primary returns to opaque
  `XRGB` as soon as playback pauses.
- Underlay `zpos` support varies across drivers; refusals are memoized once
  per configuration (ADR-0270).
