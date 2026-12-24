---
id: ADR-0322
title: "Overview layout lifetime and dense placement"
status: accepted
date: 2026-12-16
scope: shell, compositor
superseded_by: null
negative_knowledge: true
---

# 0322. Overview layout lifetime and dense placement

- Status: Accepted
- Date: 2026-12-16

## Context and Problem Statement

[ADR-0321](0321-screen-relative-overview-placement.md) introduced spatial
placement. Its 32-client cutoff, flat fallback and stateless updates caused
unrelated clients to move when one was added or removed. The shell built
chrome before the compositor painted the clients. Two calls to a pure solver
still allowed them to sample different reveal times.

## Decision Drivers

Preserve useful spatial cues at high density. Keep the pointer on a surviving
target after a close. Respect reduced motion. Avoid geometry work per output
or per animation tick when only the reveal or shadow strength changes.

## Considered Options

- Keep stateless layout and animate only the compositor textures.
- Freeze every slot until exit and place new clients only in remaining gaps.
- Retain a session layout keyed by window identity and publish it with chrome.

## Decision Outcome

The third option replaces the lifetime and density rules of ADR-0321.
The shell owns the source geometry, target, current placement and reveal.
The renderer consumes an immutable snapshot by window ID in scene stacking
order. Navigation uses destinations. Pointer input and captions follow visible
geometry. A placement change invalidates the shell scene while overview is
active, including the closing animation.

The compositor indexes the union of preview window IDs once per scene in
authoritative surface order. A window consumes its own mixed SHM and DMA-BUF
tree. Main previews and workspace miniatures keep distinct visibility filters.
Both project source edges into the viewport already fitted by layout. Fitting
a second time after rounding can shrink a root by one pixel, split adjacent
children and force a more expensive clip path. The shell skips
transparent caption construction while continuing geometry and input updates.

The workspace rail answers where windows are. The central overview answers
which windows can be selected. Applying the selection layout to both loses
overlap, occlusion and the position of a familiar window. Each rail viewport
therefore fits the logical output aspect ratio within the shelf. Project
surface edges from desktop coordinates, including the output origin, before
clipping. Membership selects the tile. The observed scene supplies stacking
order, including focus raises. Exclude minimized windows. One batch serves
all tiles, including inactive workspaces. Each surface retains its own bounds
inside the window scissor and the rounded tile. The main view still exposes
covered clients. Pixel tests exercise coincident windows, raising a partially
covered client, minimizing it and transferring its peer to another workspace.

The shell distinguishes input ownership from the visible reveal. The
compositor uses the same reveal for drawing, wallpaper visibility, damage
occlusion and plane assignment. Opening owns the scene at zero progress.
Closing may release input while thumbnails remain visible. Keep hardware
plane bypass blocked until the preview pass ends, including on every
physical output. Preserve the existing submission and buffer release order.

Damage assessment and plane planning use the same physical desktop snapshot
within one iteration. Wayland records the length of the toplevel and popup
DMA-BUF prefix before appending subsurfaces. The planner takes ownership of
the descriptors and a window ID per SHM surface. This retains the candidate
counts and rejection reasons without a second visibility walk. Do not keep
these descriptors across another Wayland dispatch. A single DMA-BUF
subsurface cannot qualify as a direct primary candidate.

Desktop damage occlusion cannot determine preview visibility during travel.
Layout and hit testing stay in logical coordinates. For both the rail and
the main view, round each viewport edge once in physical pixels before
projecting the surface tree. Preserve offscreen coordinates until clipping.
Use the same physical box for the root, scissor and shadow. Scale radii,
shadow offset and blur with the output. This keeps fractional-scale roots
on the image path and prevents independent rounding of adjoining edges.

For a window touching a workspace corner, the tile supplies rounded
coverage and the window supplies both its texture mapping and scissor.
Optics can project the original UV mapping onto a pixel-aligned tile quad
under uniform scale for circular corners and source-over blending. Keep
out-of-range UVs for sampler addressing. The compositor retains responsibility
for stacking and scissoring. Changing the tile must never stretch a window.

During the overview reveal, submit small SHM repairs for the visible
workspace after shell preparation and before damage assessment and target
acquisition. Include desktop-occluded windows because they can become visible
in the overview. Skip this pass during session lock and screenshot freeze.
The compositor schedules the pass and accounts for it as render CPU time.
The renderer owns cache eligibility, damage mapping and the existing 256 KiB
per-call limit. Charge the actual upload rectangle. Skip oversized repairs
without starving smaller ones later in the list. The normal draw still
handles new, incompatible or deferred textures and the other workspaces.
This preparation neither acknowledges damage nor releases client buffers.

For the main view, walk the current preview stack front to back in physical
pixels. Only a single opaque SHM root matching its window and already resident
at the current generation, color and dimensions may participate. Subtract
only its interior inset to the circular corner's diagonal intersection
plus a filtering guard. Bound both the number of covers and the number of
fragments. Under pressure drop coverage or draw the whole cell.

A single bounding scissor can span almost the entire cell when only narrow
strips remain visible around a foreground window. Use disjoint scissors for
two to four remaining pieces when their combined area is at most half the
bounding box. Four is the maximum number of strips left by subtracting one
rectangle. The area threshold is a tuning choice to limit extra CPU draws.
Otherwise use the bounding scissor. All pieces keep the same texture map
and rounded clip. Paint back to front and draw the shadow only once.

Query the shadow separately before adding its caster to the
cover set. Include the shifted three-sigma extent and rasterization fringe
in the query. A hidden caster may still cast a visible shadow. Apply the
result as a scissor without changing the original shadow geometry. Validate
against an unclipped GPU readback whenever Optics changes these bounds.
Other trees retain their ordinary
upload, synchronization and paint path. No visibility decision survives the
frame or affects the workspace rail, hit testing or client lifecycle.

The spatial solver uses available logical space to estimate capacity using
caption-height squares with full clearance. Above that capacity or when a
poor fit would cost more than the existing readability allowance, use compact
bands. Divide the remaining source order by remaining aspect weight. Distribute
horizontal slack monotonically by source center. Compress elevations within
each band using at most half the inter-band gap. Coincident anchors have no
directional information and remain balanced. Neither path switches at 33.

Keep wallpaper and scrim separate in scene semantics. The wallpaper
renderer owns sampling, cropping and media updates. The shell supplies
the scrim color and reveal opacity. Optics can combine adjacent full-target
image and solid draws after verifying matching coverage, source-over
blending and identical effective scissors. The operation uses premultiplied
linear color after texture decoding. It preserves the contribution of the
destination through translucent images. Rounded clips and intervening
draws keep their original order. This requires no cached wallpaper copy
or alternative scene for animated media.

### Invariants & Behavioral Boundaries

- Focus, pointer motion and restacking leave target geometry unchanged.
- Removal alone preserves surviving targets. Closing the overview clears
  its vacancies. An insertion or geometry change can also reclaim them.
- For one incoming or repositioned window, test its proposed target against
  all surviving destinations, including their captions. Keep the other
  destinations when the new one clears them.
- Retarget surviving clients from the displayed placement over 180 ms.
  Reversal of the independent reveal must still reach the real source.
  Reduced motion settles geometry immediately.
- Input sends signed travel measured from gesture start. The shell anchors
  that travel at its current reveal, including when a swipe interrupts a
  settling animation. Release and cancellation keep the runtime policy.
- Intermediate rectangles may overlap. Input follows the frontmost visible
  client before considering a caption. The final solve reserves captions.
- The first placement after a fresh open is independent of previous sessions.

## Rejected Alternatives & Negative Knowledge

A texture-only animation leaves controls behind. Permanently fixed slots
cannot accommodate new large clients in a crowded output. Repacking on every
close makes successive selections a moving target. Clamping every elevation
independently flattens the extremes of dense bands. Project the range together.

## Consequences

The session retains linear state. Full pair separation takes quadratic work
only on changed geometry within the output capacity. Vacancies may remain
visible until the next solve. A newly mapped window appears at its destination
and the surviving windows may travel around it. Dense layouts can share pixel
coordinates on one axis. A session reset deliberately restores full packing.

### Verification

The desktop automation suite checks spatial ordering, fractional scale,
stacking, focus changes and minimization. The controlled SHM fixture checks
whole-frame streaming and exact partial damage on a private socket.

Follow the [overview verification guide](../dev/guides/verification/overview-pacing.md)
for the workload matrix, trace collection, physical flips and gesture checks.
The [trace reference](../dev/internals/investigations/overview-pacing.md) defines timing fields
and instrumentation limits. Rendering time alone cannot prove display cadence.
