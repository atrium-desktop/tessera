---
id: ADR-0308
title: "Adaptive Hot Zones and Notification Placement"
status: superseded
date: 2026-12-12
scope: desktop, config, shell, runtime, settings, ipc
superseded_by: ADR-0326
negative_knowledge: true
---

# 0308. Adaptive Hot Zones and Notification Placement

- Status: Superseded by [ADR-0326](0326-flexible-hot-zone-placement-and-overview-preview.md)
- Date: 2026-12-12
- Amends [ADR-0239](0239-the-control-center-is-a-right-anchored-sheet.md), [ADR-0254](0254-dual-channel-reachability-and-component-mounted-hot-zones.md) and [ADR-0267](0267-in-bounds-bezel-flush-hot-zone-geometry-and-damage-parity.md)

## Context and Problem Statement

Users need separate access to quick controls and retained notifications.
A single edge target can offer both actions. A fixed row of triggers crowds
small outputs, and a fixed slide direction makes a sheet appear to come
from somewhere other than its trigger. Keyboard shortcuts and incoming
notifications also need predictable placement when the pointer is elsewhere.

## Decision

The compositor resolves named positions along each edge independently using
its logical length. The center is always available. At 800 logical pixels
the edge gains start and end, at 1200 it gains before and after the center,
and at 1800 it gains near-start and near-end. Positions divide the edge into
equal intervals. Corners remain independent.

The default top end position and top-right corner share a click mapping.
Left-click opens Control Center and right-click opens Notifications. A short
dwell reveals a hint. Each custom click mapping can declare a distinct
secondary action explicitly. A hover mapping owns only its dwell action.

For each sheet the first primary binding determines placement. If there is
none, the first secondary binding applies, followed by the top end default.
Corners map to the corresponding end of the top or bottom edge. Outer slots
align the sheet with the usable corner. Interior slots center it on their
trigger and clamp it within reserved bounds. An unavailable interior slot
centers the sheet for keyboard access. This order also applies to shortcuts
from another slot and to unsolicited banners.

The compositor publishes the ordered bindings and default Dock edge in
`SettingsSnapshot.hot_zones`. Both presenters derive their anchors from
that mapping. Settings edits a draft, keeps saved positions available for
editing on smaller outputs, and submits one revisioned `SetHotZones` on
Apply. Protocol 39 requires `WriteSettingsHotZones` for this edit. The
configuration store preserves declaration order, dwell and proximity.

The shell owns one modal grab for the two sheets and presents one at a
time. A targeted close affects only the named sheet. Global dismissal
gestures close whichever sheet is visible. The shell's `components::notifications` module owns the retained list,
banner lifetimes, card drawing and overflow layout. Both presenters and
Control Center use `components::sheet` for placement and reveal motion.
The compositor retains the authoritative queue across shell restarts as
specified in [ADR-0297](0297-shell-client-panel-role-and-supervision.md).

## Invariants and consequences

- An unbound or unavailable position has no trigger, hover action, hint,
  animation or damage. Resizing and rebinding cancel pending interactions
  and retire previously drawn pixels.
- The trigger, paint and damage rectangles derive from the same geometry.
  Slots stay clear of corners. Fullscreen and modal suppression still apply.
- Banners and history enter from their common edge. Newest cards sit nearest
  the top or bottom origin, with up to five faces and two inset backs.
  Bottom layouts reverse scrolling and navigation. Reduced motion snaps.
- Opening history consumes pending banners. While history is visible, new
  posts reach the list without starting a popup. Reconnecting and loading
  the retained queue never replay old messages.
- An explicit binding list replaces the defaults. A custom top-right
  binding needs `secondary = "notifications"` to provide that action.

## Rejected alternatives

Numbering positions by their current index would silently change a binding
when the display crosses a size threshold. Using the last pointer activation
for placement would make the next notification unpredictable. Separate
notification crates would add an API boundary between views that already
share the same rendering dependencies and lifetimes.

## Verification

Desktop and config tests cover thresholds, ordering, validation and anchor
serialization, including reordered bindings and the distinction between
an empty list and defaults. Settings tests exercise draft conflicts and
Apply. IPC tests cover version and authority checks. Shell tests cover button dispatch, idle and suppressed slots,
retirement, reserved edges, reduced motion, scrolling and banner consumption.
The Wayland shell test moves a visible banner by changing settings, opens
history at the new edge and checks targeted close and popup suppression.
