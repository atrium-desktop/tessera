---
id: ADR-0319
title: "Overview justified rows and direct manipulation"
status: accepted
date: 2026-12-16
scope: shell, compositor, settings
superseded_by: null
negative_knowledge: true
---

# 0319. Overview justified rows and direct manipulation

- Status: Accepted
- Date: 2026-12-16

## Context and Problem Statement

[ADR-0116](0116-overview-gesture-top-rail-and-spatial-slots.md) established
spatial continuity, live workspace miniatures and a shared geometry contract.
Proportional packing subsequently allowed a large client to dominate the
picker. Independent caption pills followed each bottom edge. The workspace
shelf, focus ring and caption all claimed emphasis. The same title could
identify several Settings pages.

## Decision Drivers

A user should be able to scan aligned captions, distinguish two instances
and predict the target of Enter. Preserve live content, input accuracy and
the original z-order during travel. Keep model, geometry and rendering
separate. Respect reduced motion and explicit high contrast.

## Considered Options

- Equal slots with letterboxing.
- Proportional natural dimensions with independent caption baselines.
- Justified rows with a native-size ceiling and a reserved caption band.

## Decision Outcome

Adopt justified rows. This amends the layout and gesture decisions in
ADR-0116. Keep the existing bindings, modal routing and top rail.

- Shell layout partitions vertical neighbours by summed aspect ratio,
  then orders each row horizontally. It scores candidate row counts by
  summed square root of visible area. This gives each window a voice
  without letting large clients dominate quadratically. Native-size
  exceptions share a bottom edge. Sparse rows are capped at 125 percent
  of the average available height. Bound search to twelve rows and use
  greedy partitioning above 32 clients.
- Shell chrome owns one selection and the caption. The theme's control
  radius clips previews. The focus outline sits outside the client. Pointer
  hover changes only shadow strength unless movement selects a new target.
  The workspace mark is neutral. Labels sit below live pixels. A single
  workspace has no rail hit area. Each tile samples the already
  uploaded 2D wallpaper with a cover crop and rounded edges. Model-only
  and parallax scenes fall back to a tinted backdrop. Each miniature has
  its own scissor and clip. A shared clip extended the last client's edge
  pixels across the whole tile in headless rendering.
- The compositor owns client textures, clipping and shadow drawing. Use a
  stronger theme scrim over the existing desktop. No additional wallpaper
  capture or per-frame blur dispatch is needed. This also works with a video
  or model wallpaper without replaying its clock for each workspace.
- Both pickers consume shared client breadcrumbs and icon aliases. Settings
  publishes its localized page identity via xdg_toplevel. Keep arbitrary
  third-party titles intact until measured truncation. Omit unresolved
  Overview icons to avoid repeated generic badges.
- Runtime input owns axis lock, direction, cancellation and the commit
  threshold. Shell owns normalized progress and settling. Up and down
  swipes can reverse before release. Reduced motion holds the originating
  endpoint until release. Keyboard and click activation remain immediate.

### Invariants & Behavioral Boundaries

- Paint and pointer hits consume the same interpolated rectangle. Keyboard
  navigation uses the settled destination. Hover cannot resize either.
- Never enlarge a utility above native size. Preserve client aspect to
  pixel rounding and reserve title space before sizing previews.
- Focus and Enter resolve the same selectable window. Read-only mirrors
  remain excluded. Interaction Domain transfers retain authority checks.
- The window list stays in source order. Geometry ties use stable ids.
  The same unchanged input must produce identical placements.

## Rejected Alternatives & Negative Knowledge

### Equal slots and free-form relaxation

Equal slots lose usable area with mixed aspects. Unbounded overlap
relaxation makes input targets depend on solver convergence. Natural
proportions reward a maximized client twice, in size and visual contrast.

### Independent controls for each caption

Pills and repeated accent surfaces imply extra hit targets. Keep semantic
states in the outline and title. A full-width rail and an extra glass pass
also add layers without improving window identification.

### Inferring titles from application-specific punctuation

Dots, hyphens and pipes can be meaningful document content. Parsing them
or inspecting client pixels risks misidentification. The publisher owns
the title. Icon lookup uses catalog identities.

### Velocity prediction and animated reflow on every topology change

Device velocities vary. A reversible distance threshold is predictable
and testable. Recompute on membership changes without retaining dead
surfaces. Movement of surviving windows after a row repartition is an
accepted cost. Revisit with measured selection errors.

## Consequences

Very narrow previews can show only a shortened caption. Tiles share the current
wallpaper frame across workspaces. The design trades strict relative size for scan order. Validate
mixed portrait and wide clients, dense grids, swipe reversal, keyboard
focus, reduced motion and actual compositor presentation.
