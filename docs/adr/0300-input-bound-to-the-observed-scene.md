---
id: ADR-0300
title: "Bind visual input to the observed scene"
status: accepted
date: 2026-12-09
scope: authority/observation, wayland/input, capture, ipc
superseded_by: null
negative_knowledge: true
---

# 0300. Bind visual input to the observed scene

- Status: Accepted
- Amended by: [ADR-0309](0309-reviewed-handoff-and-computer-use-recovery.md)
- Date: 2026-12-09
- Amends: [ADR-0102](0102-actor-scoped-semantic-observation-and-transactional-actions.md)

## Context and decision drivers

Protocol 37 delivers window placements, logical capture region, image size,
scale and a single-use observation token together. An Actor supplies a window
and window-local logical coordinates for input. The authority kernel compares
the complete observed window with its current state. The Wayland projection
folds descendant surface generations into that comparison. An animation
in a sibling surface can invalidate an otherwise stationary button. Manual
image-to-window conversion also makes cropped or scaled captures easy to
misinterpret. The design must preserve strict rejection whenever the compositor
cannot establish continuity. See the [observation implementation](../../crates/tessera-authority/src/authority/observation.rs)
and the [Wayland snapshot](../../crates/tessera-wayland/src/server/interaction_domain.rs).

## Decision outcome

Keep one observation lease and one dispatch path. A pointer intent
identifies the expected window and one of two coordinate spaces.

| Input space | Evidence required | Commit rule |
|---|---|---|
| Window-local logical coordinates | Window observation or directed domain capture | Preserve strict full-target validation. Keyboard and held-state actions also validate current seat, destination, focus/grab and applicable input state. |
| Pixel in the delivered domain image | The specific directed capture, bound to this Actor and carrying that image's immutable mapping | Resolve the pixel through the recorded scene, re-hit the current directed scene, validate the expected window, receiving surface and visible evidence below. |

An image pixel uses the original encoded raster's top-left origin and
half-open bounds. Map its center through the crop, scale, output transform
and placement used to render that frame, including surface viewport and
subsurface offsets. Use the same scene mapping and rounding as input hit
testing. An adapter which resizes an image must map its own display pixels
back to that original raster or decline the action. A window-only capture,
video frame, screenshot file or topology-only observation carries no proof
for an image-space click.

### Invariants & Behavioral Boundaries

1. Capture the mapping and authorized scene facts at the same snapshot as
   the pixels. Keep evidence behind the opaque lease. Bound bytes, surface
   records, lease count and lifetime. Recheck authority before delivering
   an asynchronous capture. Discard expired or over-budget evidence.
2. Keep the existing checks for principal, connection, capability, allowed
   resources, live control, active seat and session. Verify the receiver,
   input region, stacking, clip, transforms, popup/grab path and target-local
   position. A changed dependency rejects the complete batch before input.
   An untrusted client cannot choose a smaller evidence region to waive a check.
3. Start with a conservative relaxation for a single positioned click.
   Require the visible receiving surface's content generation and the
   composition covering its visible footprint to match. A sibling repaint
   wholly outside that footprint may proceed. A repaint in the same client
   buffer uses the strict content check. Missing mapping, uncertain occlusion
   or an unproven hit path always returns `stale`. Damage hints alone cannot
   establish content or meaning. Single-surface animated canvases stay on
   the strict path. Broader acceptance requires measurements and a separate
   proof.
4. Prepare a whole batch before delivering it in seat order. Continuous
   drags and shortcuts stay on the strict path, including balanced releases
   and cleanup on interruption. A sequence that depends on an application
   response, such as opening a menu then selecting an item, needs a fresh
   observation between the two decisions. The compositor guarantees the
   receiving surface and input ordering. Applications own widget identity.
5. Return bounded, typed reasons for a fresh observation, such as expired
   evidence, geometry change or changed receiving surface. Filter diagnostic
   detail to the Actor's current scope. Reuse the directed render path and
   event-loop budget. Encoding, fence waits and unavailable evidence must
   never make the frame owner wait for the Agent.

## Consequences and rejected alternatives

Window-local input remains useful for callers that know the logical
geometry. Image-space input makes the common screenshot workflow precise
without exporting global coordinates. Comparing only a point or pixel color
would accept an identical-looking replacement popup. Accepting every
unchanged window ID would miss input-region and focus changes. Comparing
entire framebuffers or routinely hashing GPU readbacks on the frame thread
would add latency to unrelated users. The surface-level proof trades some
unnecessary retries for a bounded implementation using existing scene facts.

## Verification

Round-trip cropped captures at fractional scale on rotated outputs and
test all four image edges, including coordinates just outside them. Render
two distinguishable sibling surfaces. Repaint only the unrelated sibling
and assert exactly one click at the intended client-local position. Repeat
with an overlapping popup, a changed input region without a buffer change,
a replaced buffer of identical size and an expired token. Each case must
produce zero stale deliveries. Run the same assertions through raw IPC and
the shipped MCP bridge.
