---
id: ADR-0269
title: "Compositor outer shadows stay in Primary under overlay offload"
status: accepted
date: 2026-11-27
scope: composite/presentation, composite/renderer, runtime/scanout, runtime/damage
superseded_by: null
negative_knowledge: true
---

# 0269. Compositor Outer Shadows Stay in Primary Under Overlay Offload

- Status: Accepted
- Date: 2026-11-27
- Deciders: Tessera Maintainers
- Amends: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md)
  (a window that casts a compositor shadow is no longer rejected as scene
  feedback; the Primary pass keeps that shadow when the window is offloaded),
  [ADR-0268](0268-per-output-overlay-offload-and-overlay-only-commits.md)
  (the overlay-only fast path must observe activation-driven shadow changes)

---

## Context and Problem Statement

[ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md)
rejects a candidate whose window carries "scene feedback". The runtime folded
`tessera_composite::window_casts_shadow` into that fact, and that predicate is
true for every mapped, non-maximized, non-fullscreen floating window. Under
`TESSERA_OVERLAY_OFFLOAD=1` every floating window was therefore rejected with
`scene-feedback`, including an opaque single-surface video or game window, and
the validation runbook had to tell testers to tile the window first.

The Primary pass also removed the whole tree of the excluded window,
shadow included, so simply lifting the rejection would have dropped the
offloaded window's shadow.

A compositor window shadow does not modulate the window's pixels. The resize
shadow (`Resize`) strokes only outside the window rect. The blurred shadow
(`Soft`) is built from the window's geometry and activation state, never from
client pixels. Its part beneath the window rect is hidden by the opaque window
in composition, and is hidden the same way by an opaque overlay plane stacked
above Primary.

## Decision Drivers

- Floating opaque video and game windows are the main windowed offload
  workload. Requiring tiling makes the feature unreachable in a normal session.
- Offload must stay pixel-equivalent to composition: the user must not see
  the shadow disappear when a window starts scanning out.
- The planner stays a pure value layer, and Plan / Prove / Present is
  unchanged: no candidate skips the complete-set `TEST_ONLY`.

## Considered Options

- **Option 1**: Keep the offloaded window's outer shadow in Primary and drop
  the shadow from scene feedback.
- **Option 2**: Keep rejecting shadowed windows.
- **Option 3**: Hide the shadow while a window is offloaded.

## Decision Outcome

Chosen option: Option 1.

1. **Scene feedback means pixel modulation only.**
   `tessera_composite::window_modulates_own_pixels` (attention pulse, modal
   suspension dim, or an in-flight transition) is the single source of
   `OverlaySurfaceFacts::scene_feedback`. Casting a shadow is not part of it.
2. **Exclusion removes the client tree, not its decoration.** The ordered
   Primary pass keeps an unpainted entry for each surface of an excluded
   window. The first entry anchors the window's `Resize` or `Soft` shadow at
   the window's z-order. Client blits and window feedback are skipped for the
   excluded tree, and windows above it still paint over its shadow.
3. **Shadow changes reach Primary.** Every input that changes the offloaded
   window's shadow already produces Primary damage, so `present_overlay_only`
   never skips a shadow repaint:
   - activation (`state.activated`) changes add the old and new focused
     windows' rects, inflated by a margin that covers every shadow style
     (`focus_change_damage_rects`);
   - moves and resizes change the surface placement, which damages the old
     and new `SurfacePlacement::bounds()` (window rect plus shadow skirt) on
     Primary;
   - a `[ui] window_shadow` change arrives through a config reload, which marks
     chrome dirty and forces a full repaint.

The rest of ADR-0235's candidate contract is unchanged: topmost, single
surface, opaque, identity mapped, not color managed, no chrome or software
cursor overlap, one output.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-161] Outer Shadows Are Not Overlay Scene Feedback.` A window's
  compositor outer shadow never rejects it as an overlay candidate. While the
  window is offloaded, Primary paints that shadow at the window's z-order and
  paints none of the window's client surfaces or pixel feedback. Only
  pixel-modulating feedback (attention pulse, modal dim, transition) blocks
  offload.
  **Enforcement:** `test_inv_arch_161_outer_shadow_is_not_overlay_scene_feedback`,
  `excluded_overlay_window_keeps_its_shadow_anchor_in_z_order`, and the
  integration test
  `floating_shadowed_window_is_an_overlay_candidate_until_feedback_modulates_it`.
- `[INV-ARCH-162] Activation Changes Repaint the Offloaded Window's Shadow.`
  A change of the activated window damages Primary over both windows' shadow
  reach, so a focus toggle on an offloaded window cannot take the overlay-only
  path with a stale shadow. Unchanged focus adds no Primary damage, so
  steady-state buffer swaps keep the zero-GPU path (`[INV-ARCH-131]`).
  **Enforcement:**
  `test_inv_arch_162_overlay_window_activation_toggle_dirties_primary_shadow`
  and `focus_change_margin_covers_every_shadow_style`.

## Rejected Alternatives & Negative Knowledge

### Option 2: Keep rejecting shadowed windows
- **Why considered**: It is the most conservative reading of "no effects near
  an overlay".
- **Why rejected**: It confuses decorating a window with modulating it. The
  rule made windowed offload unreachable for floating windows, which is
  nearly every window in a default session, and bought no correctness: the
  shadow never blends over the window's pixels.

### Option 3: Hide the shadow while the window is offloaded
- **Why considered**: It needs no renderer change.
- **Why rejected**: Offload would become visible: the shadow would blink
  away whenever plane allocation succeeds and come back on every fallback.
  Offload must be pixel-equivalent to composition.

### Do not extend this to rounded corners or translucent edges
- Live windows are not rounded-clipped by the compositor today
  (`MappedSurfaceStyle` applies only to transient previews). A future
  rounded-corner mask on live windows *would* modulate the window's own pixels
  and must join `window_modulates_own_pixels`. An overlay plane cannot express
  a rounded mask.

## Consequences

### Positive
- Opaque floating video and game windows reach the complete-set `TEST_ONLY`
  and can be scanned out windowed with their shadow intact.
- The validation runbook no longer needs tiling just to get a candidate.

### Negative / Trade-offs
- A focus change now repaints a Primary region under an active overlay. This
  is a single frame per focus change, not a steady-state cost.
- The focus-change margin (48 logical px) must keep covering the largest
  shadow reach. `focus_change_margin_covers_every_shadow_style` fails if a
  shadow grows beyond it.
