---
id: ADR-0321
title: "Screen-relative overview placement"
status: accepted
date: 2026-12-16
scope: shell, compositor
superseded_by: null
negative_knowledge: true
---

# 0321. Screen-relative overview placement

- Status: Accepted
- Date: 2026-12-16

## Context and Problem Statement

This amends the preview placement decision in
[ADR-0319](0319-overview-justified-rows-and-direct-manipulation.md).
Sorting by source position preserved reading order but erased differences
in elevation within each row. A user looking for the window they left high
on the right could lose that cue. The shelf, captions and direct manipulation
contract remain in effect.

## Decision Drivers

Preserve spatial memory where geometry provides useful cues. Keep captions
associated with their previews through proximity and clear space. Preserve
alignment for tiled peers and legibility when several clients occupy one spot.
The same inputs must give the same targets during rendering and hit testing.

## Considered Options

- Justify every row after sorting the sources.
- Apply iterative repulsion to overlapping rectangles.
- Project screen centers and solve a bounded set of separation constraints.

## Decision Outcome

The shell projects each window center relative to its original output into
the usable preview frame. This maps the screen center to the frame center
even when the workspace shelf takes space above it. Clamp off-screen centers
at the output edges. Keep source aspect ratios within pixel rounding and
compress large area differences without enlarging small windows.

For each pair choose the axis with the larger displacement relative to the
space required for separation. Order by projected coordinate and break ties
by window ID. The resulting acyclic constraints permit reverse bounds and
forward placement. Average the two feasible directional placements to share
displacement. When full size cannot fit, search the common scale in twelve
bisections. Grow the positioning reserve with the required shrinkage up to
six percent of the fitted scale. Applying the entire reserve on the first
pixel of overflow caused a visible size jump.

### Invariants & Behavioral Boundaries

- Include caption clearance in vertical separation and at the bottom edge.
  Preserve input order when returning targets to the animation and input paths.
- Derive both row dimensions from the fractional fit before rounding.
  Deriving width from the minimum one-pixel height can overflow the frame.
- Hit-test live client pixels in stacking order before visible captions.
  Honor both pointer edges when a click arrives between frames.
- Use balanced rows for a single window, coincident anchors, infeasible
  constraints or more than 32 windows. This caps pair construction at 496.
- Keep spatial placement when its sum of square roots of preview areas is
  at least 80 percent of the row score. This heuristic limits shrinkage in
  long chains. The scale reserve and score threshold are design choices.
- Recompute from current geometry without layout history. A change of focus
  alone cannot change targets. Adding or removing clients can change the fit.

## Rejected Alternatives & Negative Knowledge

Artificial alternating offsets invent positions even for aligned sources.
Unconditional rows discard useful offsets. Iterative forces require convergence
and stopping rules on the rendering path. A forward-only placement pushed
the six-client example toward the bottom right. Mirror tests guard against
reintroducing that directional preference.

## Consequences

The solver adds quadratic work within a fixed window limit. Dense scenes
may still form rows. Crossing a separation-axis or readability threshold
can rearrange windows. Geometry tests cover reflection, tiling, stacking
order and clearance. Headless compositor tests sample staggered clients
and fully occluded clients independently. A nested compositor test sends a
Wayland pointer click from the parent to the presented caption and checks
the resulting client activation.
