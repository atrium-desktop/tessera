---
id: ADR-0298
title: "Dock Shell-Thread Ownership, Unified Interactive Bounds, Input-Region Re-Hit, and Workspace-Global Window Sync"
status: accepted
date: 2026-12-08
scope: shell/dock, shell-client, wayland, ipc
superseded_by: null
negative_knowledge: true
---

# 0298. Dock Shell-Thread Ownership, Unified Interactive Bounds, Input-Region Re-Hit, and Workspace-Global Window Sync

- Status: Accepted
- Date: 2026-12-08
- Deciders: Tessera Maintainers
- Extends: [ADR-0297](0297-shell-client-panel-role-and-supervision.md)

---

## Context and Problem Statement

Moving desktop chrome out of the compositor into the supervised `tessera-shell`
process ([ADR-0297](0297-shell-client-panel-role-and-supervision.md)) surfaced
three architectural boundary gaps around the Dock:

1. **Thread ownership question.** Whether the Dock should run on its own thread
   or stay on the `tessera-shell` UI thread alongside `Pivot`, `ControlCenter`,
   `GlanceHud`, and `Toast`.
2. **Premature autohide collapse on hover.** Hovering over an expanded or
   magnifying Dock caused it to retract automatically:
   - `Dock::input_region`, `captures_pointer`, `hit_test_tiles`, and
     `step_autohide_motion` each computed geometry independently from the
     unmagnified resting bar (`DOCK_PANEL_HEIGHT = 74px`), excluding magnified
     tile protrusion (`DOCK_TILE_MAX = 84px`, ~23px above the bar), widened
     magnified bar wings, and the resting destination corridor while sliding in.
   - Crossing out of the undersized `wl_surface.input_region` triggered
     `wl_pointer.leave`, which `tessera-shell-client` encoded as sentinel
     `AWAY = (-10_000, -10_000)`; during reveal (`0.001 < reveal < 0.999`),
     `detect_cursor_retreat` treated that sentinel as a directional retreat
     swipe and latched immediate dismissal (`dismiss_latched = true`).
   - Committing a changed `wl_surface.input_region` on an already-mapped
     surface did not re-evaluate stationary pointer focus in `tessera-wayland`,
     so a Dock summoned under a resting cursor never received `wl_pointer.enter`
     until the user moved the mouse.
3. **Blindness to running applications.** `tessera-shell-client` only called
   `Shell::set_windows` on `LinkEvent::Windows` and never populated
   `Shell::set_all_windows`, while `Dock` builds running dots, transient tiles,
   and Live Previews strictly from `ChromeUpdate::AllWindows`. In addition,
   IPC only exposed visible-workspace windows (`Request::GetWindows`) and only
   broadcast `Event::WindowsChanged` on visible-workspace changes.

## Decision Drivers

- **KISS & Occam's Razor:** Keep the minimum number of threads, geometry
  sources, and wire primitives required for correctness.
- **Single source of truth:** Pointer capture, Wayland `input_region`,
  autohide keep-alive, and tile hit-testing must never disagree on the Dock's
  interactive bounds.
- **Protocol-level correctness:** Fix stationary-pointer focus coherence in the
  Wayland compositor itself so every surface benefits, rather than adding
  client-side workarounds.

## Considered Options

- **Option 1 (Chosen):** Keep the Dock on `tessera-shell`'s single UI thread;
  unify all Dock interactive checks around one `Dock::live_interactive_bounds`;
  treat out-of-display coordinates as pointer absence (never retreat); re-hit
  stationary pointer focus on mapped `wl_surface.input_region` commits; and add
  `Request::GetAllWindows` (reusing `Response::Windows`) so `tessera-shell`
  syncs both `set_windows` and `set_all_windows` atomically.
- **Option 2 (Rejected):** Move the Dock onto a dedicated thread inside
  `tessera-shell` (or a separate process) with its own `wl_surface`.

## Decision Outcome

Chosen option: **Option 1**.

### Invariants & Behavioral Boundaries

- `[INV-DOCK-THREAD-01] Single Shell UI Thread`: The Dock remains a pure UI
  component on `tessera-shell`'s single UI thread, coordinated by `Shell` with
  `Pivot`, `ControlCenter`, and overlays; blocking I/O (IPC, `.desktop`/icon
  scanning) stays on shared background worker threads.
- `[INV-DOCK-BOUNDS-01] Single Authoritative Interactive Bounds`:
  `Dock::live_interactive_bounds(display)` is the single source of truth for
  `Chrome::input_region`, `Chrome::captures_pointer`, autohide keep-alive,
  click-outside dismissal, and `hit_test_tiles`. It covers the live (widened)
  panel, live magnified tile inward overshoot, the anchored edge bezel gap,
  and — while expanding — the resting destination corridor.
- `[INV-DOCK-RETREAT-01] Pointer Absence Is Not Retreat`: Out-of-display
  sentinel coordinates (e.g. `AWAY` after `wl_pointer.leave`) must clear
  `last_cursor` to `None` and never trigger `detect_cursor_retreat` or
  `dismiss_latched`.
- `[INV-WL-INPUT-REHIT-01] Input-Region Commit Re-Hits Stationary Pointer`:
  When a mapped non-cursor, non-drag-icon `wl_surface` commits a changed
  `input_region`, the compositor schedules a pointer re-hit so
  `wl_pointer.enter` / `wl_pointer.leave` stays coherent under a stationary
  cursor.
- `[INV-SHELL-GLOBAL-WINDOWS-01] Lockstep Visible and Global Window Snapshots`:
  `Request::GetAllWindows` exposes the scope-filtered workspace-global toplevel
  set (reusing `Response::Windows`), `Event::WindowsChanged` fires on either
  visible or global window changes, and `tessera-shell` updates both
  `Shell::set_windows` and `Shell::set_all_windows` in lockstep.

## Rejected Alternatives & Negative Knowledge

### Dedicated Dock Thread Inside `tessera-shell`
- **Why considered:** To evaluate whether isolating Dock animation/input on its
  own thread would improve responsiveness or modularity.
- **Why rejected:** All blocking work (IPC, catalog/icon scanning) is already
  off the UI thread. Dock shares one `wl_surface`, one Vulkan swapchain, one
  `wl_pointer` stream, and same-frame mutual-exclusion state with `Pivot` and
  `ControlCenter`. A dedicated thread would add lock/channel synchronization
  and cross-frame races without improving latency or fault isolation (which is
  already provided by the `tessera-shell` process boundary in ADR-0297).

## Consequences

### Positive
- Hovering anywhere on a magnified, widened, or expanding Dock stays inside
  `input_region` and never causes spurious collapse.
- Stationary cursors immediately receive `wl_pointer.enter` when a summoned
  Dock or popup expands its `input_region` underneath them.
- `Dock` in `tessera-shell` accurately reflects all running applications across
  workspaces (running indicators, transient tiles, focus-on-click, and Live
  Previews).
- Net reduction in duplicated geometry logic inside `dock/rendering.rs`.

### Negative / Trade-offs
- `Refresh::Windows` in `tessera-shell-client` performs two sequential IPC
  queries (`GetWindows` + `GetAllWindows`) on the background `shell-command`
  thread whenever windows change; both are fast local Unix-socket reads off
  the UI thread.
