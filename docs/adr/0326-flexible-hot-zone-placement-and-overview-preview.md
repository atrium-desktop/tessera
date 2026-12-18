---
id: ADR-0326
title: "Flexible Hot Zone Placement and Overview Preview"
status: accepted
date: 2026-12-18
scope: desktop, config, shell, runtime, settings, i18n
superseded_by: null
negative_knowledge: true
---

# 0326. Flexible Hot Zone Placement and Overview Preview

- Status: Accepted
- Date: 2026-12-18
- Supersedes [ADR-0308](0308-adaptive-hot-zones-and-notification-placement.md)

## Context and Problem Statement

ADR-0308 divided each screen edge into 1, 3, 5, or 7 discrete named slots
(`Start`, `NearStart`, `Before`, `Center`, `After`, `NearEnd`, `End`) gated by
hard logical-length thresholds (800, 1200, 1800 px). That design created three
structural limitations:

1. **Rigid edge placement**: users think in physical screen intent ("right-top
   clear of window controls", "left 30%"), not seven abstract slot names that
   shift or go dormant across displays.
2. **Duplicated, illegal-state-prone types**: `HotZoneSlot` (8 variants) +
   `EdgePosition` (7 variants) + `SheetAnchor { edge, position, corner }` had to
   reject corner/position combinations at runtime and duplicate geometry
   calculations across `tessera-shell` and `tessera-settings`.
3. **Opaque Settings configuration**: picking abstract dot markers and dropdowns
   did not convey true trigger span, edge clearance, or how an event (left-click,
   right-click, hover) opens its component relative to the chosen position.

## Decision

### 1. Unified, Illegal-State-Free Placement Model (`tessera-desktop::hot_zone`)

Replace `HotZoneSlot`, `HotZoneSlotMask`, and `EdgePosition` with a single
sum type:

- `Corner`: `TopLeft | TopRight | BottomLeft | BottomRight`
- `EdgeOffset(u16)`: normalized permille (`0..=1000`, serialized as `0.0..=1.0`)
  along the edge's corner-safe span, retaining `Copy + Eq + Hash + Ord`.
- `HotZonePlace`: `Edge { edge: DockPosition, at: EdgeOffset } | Corner { corner: Corner }`
- `HotZoneCapability`: `{ allow_corners: bool, default_trigger: HotZoneTrigger }`
- `SheetAnchor`: `{ edge: DockPosition, at: EdgeOffset }` (corners map directly
  to `START` / `END` on their horizontal edge, eliminating `corner: bool`).

Configuration in `config.toml` uses explicit `edge` + optional `at` (default
`0.5`) or `corner` on each `[[hot_zones.binding]]`.

### 2. Single Source of Truth Geometry (`resolve_hot_zones`)

`tessera-desktop::hot_zone::resolve_hot_zones(bindings, display)` is the sole
geometry resolver consumed by `tessera-shell` (hit testing, painting, hints,
damage) and `tessera-settings` (to-scale perimeter bars):

- `EdgeOffset::START` (`0`) and `END` (`1000`) align flush to the corner safety
  margins (`CORNER_ARC_RADIUS + CORNER_EDGE_CLEARANCE`), guaranteeing
  `[INV-HOTZONE-02]` at all display sizes.
- When adjacent edge tabs would overlap on a narrow output, they shrink
  symmetrically around their centers down to `MIN_EDGE_TAB_LENGTH` (32 px);
  only if even that cannot fit does the earlier declaration-order binding win.

### 3. Direct-Manipulation Editor and Overview Trigger Preview (`tessera-settings`)

Remove the `Edge or corner` and `Position` dropdowns. Replace the static dot
map with an interactive mini-desktop Overview canvas:

- **Direct positioning**: bound edge triggers render to scale along the mini
  screen perimeter and can be dragged along or across edges/corners with gentle
  snap stops (`0% / 25% / 50% / 75% / 100%`) and neighbor collision blocking.
  Clicking any empty edge or corner selects it for immediate assignment; an
  accessible `0%–100%` slider complements dragging for keyboard precision.
- **Event & position Overview preview**: the canvas renders a stylized mini
  desktop (wallpaper, mock windows, Dock silhouette) and animates the selected
  zone's triggered effect (`ControlCenter` / `Notifications` sheets using the
  same `SheetAnchor` alignment, `Dock` reveal, `Overview` window spread,
  `ShowDesktop` slide-out, `GlanceHud` card, `Pivot` overlay) with distinct
  Click vs. Hover cues and a Left/Right-click preview toggle when a secondary
  action is bound. While dragging, it displays a steady landing silhouette
  without replaying animations, and respects `reduced_motion`.

## Invariants and Consequences

- `[INV-HOTZONE-01]` (zero idle cost), `[INV-HOTZONE-02]` (no overlap with
  corners or neighbors), and `[INV-HOTZONE-04]` (fullscreen silence) remain
  strictly enforced.
- No dormant-slot concept exists in config, runtime, or Settings.
- Old `slot` / `position` TOML keys are cleanly removed (no legacy shim).

## Verification

- `tessera-desktop`: offset round-trips, validation, tight-edge symmetric shrink
  and declaration-order priority, and settings anchor round-trips.
- `tessera-config`: `edge`/`at`/`corner` parsing, mutual exclusion, overlap
  rejection, and `ConfigStore` round-trips.
- `tessera-shell`: pairwise disjointness across displays, bezel-flush geometry,
  shared-edge click dispatch, sheet anchoring, Glance HUD and privacy indicator
  placement.
- `tessera-settings`: perimeter projection snapping, neighbor collision
  blocking, drag-to-dirty draft state, and headless panel click/render tests.
