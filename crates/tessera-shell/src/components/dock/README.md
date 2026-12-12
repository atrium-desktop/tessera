# tessera-dock

`tessera-dock` is the pure application dock chrome component for the tessera
compositor, built on the `Chrome` contract from `tessera-shell` and the shared
materials from `tessera-design` (ADR-0254, ADR-0255, ADR-0256).

## Responsibilities

- Draw a clean, symmetric bar of application tiles only — Launchpad, pinned
  applications, and transient running applications — with no system telemetry
  or workspace indicators (`[INV-DOCK-PURE-01]`).
- Support all four screen edges (`Top`, `Bottom` horizontal; `Left`, `Right`
  vertical), declaring `HotZoneSlotMask::EDGES` and `HotZoneTrigger::Hover`
  through `Chrome::hot_zone_capability`.
- Reveal and hide via a critically damped edge slide and opacity fade summoned
  by the adaptive Hot Zone system (`ChromeCommand::SummonDock`), with
  zero collapsed-capsule footprint when hidden (`[INV-HOTZONE-05]`).
- Magnify tiles under the pointer with a damped-spring reflow wave and support
  drag-to-reorder, drag-to-pin, macOS-style drag-away-to-remove (translucent
  dragged icon + floating G2 `"Remove"` callout + vacated slot collapse), and
  drag-to-edge repositioning.
- Display a crisp, non-interactive macOS-style G2 curvature-continuous callout
  label on hover for every tile (closed or running) across all four edges.
- Present a modern macOS-style G2 callout context menu on right-click with
  aligned window rows (active checkmark + window glyph), `New Window` / `Open`,
  an `Options ▸` flyout submenu (`Keep in Dock`, single-window `Maximize` and
  `Always on Top`), and bottom lifecycle actions (`Show All Windows`, `Hide` /
  `Show`, `Quit`).

## Related Documentation

- [ADR-0254: Dual-Channel Reachability and Component-Mounted Eight-Zone Hot Zones](../../../../../docs/adr/0254-dual-channel-reachability-and-component-mounted-hot-zones.md)
- [ADR-0255: Pure Dock and Transient Glance HUD](../../../../../docs/adr/0255-pure-dock-and-transient-glance-hud.md)
