---
id: ADR-0297
title: "The Desktop Shell Client: One Panel Role, Supervised Generations, and IPC-Carried State"
status: accepted
date: 2026-12-07
scope: shell, runtime/session, wayland, presentation, ipc
superseded_by: null
negative_knowledge: true
---

# 0297. The Desktop Shell Client: One Panel Role, Supervised Generations, and IPC-Carried State

- Status: Accepted
- Date: 2026-12-07
- Deciders: Tessera Maintainers
- Extends: [ADR-0294](0294-compositor-authority-and-restartable-desktop-shell.md)
  (the concrete shell protocol, supervisor, component inventory and cutover order)
- Extended by: [ADR-0298](0298-dock-shell-thread-unified-interactive-bounds-and-global-window-sync.md)

- Amended by: [ADR-0302](0302-end-to-end-high-priority-presentation-and-slow-client-isolation.md) — *End-to-end high-priority presentation and slow-client isolation*: the shell requests a high-priority GPU queue
- Amended by: [ADR-0304](0304-fail-closed-authorization-reaches-every-first-party-client.md) — *Fail-closed IPC authorization reaches every first-party client*: every shell link claims the shell scope; there is no anonymous fallback
- Amended by: [ADR-0349](0349-modular-shell-chrome-crates-and-component-previews.md) — *Modular shell chrome crates and standalone per-component previews*: separates ordinary shell-client chrome, compositor chrome, catalog, and AT-SPI into independent crates enforced by `xtask check-boundaries`
---

## Context and Problem Statement

[ADR-0294](0294-compositor-authority-and-restartable-desktop-shell.md) moves
ordinary desktop UI into one restartable shell process and keeps authority,
scene effects and trusted prompts in the compositor. It leaves four questions
open, and each one decides how much existing code survives the move:

1. **Surface model.** In-process chrome paints every component onto one
   output-sized canvas on the primary output, in output-logical coordinates,
   with per-frame pointer hit testing (`Chrome::captures_pointer`). A
   per-component surface model (a private layer-shell) would require every
   component to be rewritten around its own surface geometry and popups.
2. **State and actions.** Components read window, workspace, notification,
   settings and system snapshots and emit intents. The compositor already
   exposes almost all of that through the IPC protocol, with bounded
   admission, receipts, scopes and an audit journal.
3. **Trust.** A public client, a same-UID process or an app id must not be
   able to obtain the shell's presentation role.
4. **What moves.** `runtime.rs` registers seventeen chrome components, not the
   four the handoff named, and Pivot combines a launcher with window
   switching.

## Decision Drivers

- Preserve the components, their behavior and their visual design verbatim;
  the cutover changes who hosts them, not what they draw.
- Reuse one existing authority path for state and actions rather than
  duplicating IPC semantics in a second protocol.
- Keep input and work-area policy in the compositor: no input decision waits
  for the shell.
- One owner per surface: a migrated component is removed from the compositor
  in the same change.

## Decision Outcome

### Process and package

`tessera-shell-client` builds the `tessera-shell` executable. It links the
shared component library (`tessera-shell`), `wayland-client`, the IPC client
and Optics. Its dependency policy excludes `tessera-wayland`,
`tessera-platform`, `tessera-composite` and the composition root. It renders
through Vulkan WSI on its own device, as Settings and the locker do.

### Protocol: `tessera_shell_v1`

A private Wayland protocol (`crates/tessera-wayland-protocols/protocols/tessera-shell-v1.xml`)
with two interfaces:

- `tessera_shell_v1` (global): `get_panel(id, wl_surface)` assigns the panel
  role. One panel per generation; a second is a protocol error.
- `tessera_shell_panel_v1`: the compositor sends `configure(serial, width,
  height)` with the primary output's logical size and `closed` when the role is
  revoked. The client sends `ack_configure`, `set_reservation(top, right,
  bottom, left)`, `set_keyboard_interactivity(none | exclusive)` and `destroy`.
  Reservation and interactivity are double-buffered and apply on
  `wl_surface.commit`.
- Version 2 adds `set_paint_bounds(x, y, width, height)`. The panel may
  declare the rectangle enclosing all of its pixels when every visible
  component supplies a full footprint. A component whose only available
  geometry describes a change keeps the full panel visible. Input regions
  continue to use the configured coordinate system.

Pixels, damage, input region, opaque region, buffer release, frame callbacks,
scale (`wp_fractional_scale_v1`) and cursor shape (`wp_cursor_shape_v1`) are
ordinary Wayland. The panel is positioned at the primary output origin,
stacked above client windows and their popups, and below compositor-owned
chrome and protocol overlays (input-method popups, drag icons, cursor). The
compositor draws it only while the session is unlocked and no compositor
exclusive presentation (overview, window switcher, picker, consent prompt) is
active, and routes physical-seat pointer input to it only where its committed
input region accepts the point. `exclusive` keyboard interactivity moves
keyboard focus to the panel and returns it to the previous focus on `none`,
unmap or disconnect. Compositor key bindings are resolved before delivery.

The panel also carries what only the compositor can originate or must
decide, as typed messages rather than IPC:

- **Events (compositor to shell):** `show_osd` and `show_glance` for
  transient readings, `battery_alert` and `battery_alert_cancel` for the
  low-battery barrier, `present(surface, mode)` to toggle, open or close the
  Control Center or Pivot from key bindings, gestures and hot zones, and
  `dismiss_modal` for the modal escape chord. A command for an absent shell
  is dropped; the battery policy does not latch a crossing while no panel is
  bound.
- **Requests (shell to compositor):** `session_action` (lock, suspend,
  reboot, power off) and `open_builtin` (the screenshot selector). They are
  queued with a bound, discarded with their generation, and executed by the
  runtime: a lock through the lock path, a power transition behind the
  compositor's own consent prompt.
- **Role facts (shell to compositor, double-buffered):** `set_dock(edge,
  expanded)` places the dock's hot zone and stands it down while the dock is
  shown; `set_immersive` stands edge chrome down while Pivot or the Control
  Center is open; `set_minimize_targets` aims the minimize animation;
  `set_backdrop_bodies` reports rounded rectangles. Version 4 adds
  `set_backdrop_shapes` for curvature and callouts. The request opcode
  identifies the format because both layouts can occupy the same number
  of bytes. A newer shell sends six floats per body to older compositors.
  Only version 4 panels receive `present` for notification history.
  The compositor reserves the old `set_live_previews` request number and
  ignores its payload. It never samples client pixels for this request.
- **Event:** `summon_dock(slot)` when the compositor's hot zone summons the
  dock.
- **Heartbeat:** `ping(serial)` and `pong(serial)` check the panel's
  event loop. The supervisor keeps one probe outstanding per generation.

Opcodes follow XML order; `shell_panel_event_opcodes_match_the_protocol_table`
binds the server's constants to the generated table.

### Admission and generations

`Server::connect_shell_client` creates an anonymous socket pair, attaches the
server end, records it as the current shell client and returns the client
end. It disconnects a previous shell client first, so at most one generation
exists. The `tessera_shell_v1` global is hidden by the display's global
filter from every other client, and `get_panel` re-checks the client at
request time. A disconnect destroys the panel role, clears the reservation,
releases keyboard focus and the pointer, and damages the panel area.

The supervisor (`runtime/shell_client.rs`) obtains the endpoint on the main
loop and hands it to the session child spawner. The child receives it as
`WAYLAND_SOCKET` (close-on-exec cleared for that descriptor only), with
`WAYLAND_DISPLAY` removed, stdin closed and the frame-thread CPU pin
detached. Exits are reaped on the main loop; restarts back off exponentially
with a cap and retry indefinitely; a run that survives the crash threshold
resets the series. A process has 30 seconds to create the role. The
supervisor probes every two seconds while the panel holds input or has a
pending command, and every ten seconds otherwise. A five-second pong
deadline withdraws the generation and starts its one-second exit grace.
These deadlines wake the loop without requesting a frame. Shutdown
terminates the child after closing its connection.

Backdrop bodies apply with the panel buffer. The compositor clips their
sampling to the primary output, uses its resolved material and captures
the desktop before drawing the panel. Suppression, lock and unmap withdraw
the bodies with the panel. Hardware underlay eligibility uses the same
sampling reach as composition.

### State and actions over IPC

The shell is an IPC client of the compositor socket with two connections.
A watch connection subscribes to events; a command connection claims the
built-in `tessera-shell` scope, bound to the shell executable's verified
identity (ADR-0128), re-queries snapshots (`GetNotifications`,
`GetSystemStatus`, `GetSettings`, `GetWindows`, `GetWorkspaces`) and executes
component intents in order: `Focus`, `Minimize`, `SetWindowGeometry`,
`Close`, `SwitchWorkspaceTo`, `LaunchApp`, `DismissNotification`,
`SystemControl`, and revisioned `Settings` transactions under its session
lease. The dispatcher refuses every session command for this scope by name.
Receipts, admission limits, journal entries and refusal paths are the IPC's
own. Protocol version 37 adds `Event::NotificationsChanged`, broadcast once
per iteration when the history revision moved, so the Control Center's
history mirror follows dismissals and expiry; subscription lanes now carry
their negotiated version and withhold events newer than it. The shell derives its
design from the settings snapshot it receives (`Design::for_appearance`) and
its locale from its environment.

Notification toasts are a reaction to the `Notified` event, timed on the
shell's own monotonic clock; entries already present at connection time are
history, presented by the Control Center, not re-toasted.

### Component inventory

| Component | Owner | Reason |
| --- | --- | --- |
| Toast | Shell (migrated by this record) | Ordinary notification presentation |
| SystemOsd, GlanceHud, BatteryAlert | Shell (migrated) | Ordinary transient presentation, triggered by panel command events |
| Control Center and the SNI tray host | Shell (migrated) | Ordinary UI over IPC state and actions; power and lock through panel requests |
| Pivot | Shell (migrated) | Application discovery, search and dispatch; its window list focuses through IPC |
| Dock | Shell (migrated) for pixels, layout, pins and their persistence; compositor for the work-area policy, hot zones, minimize animation | The retired preview request has no rendering effect |
| Overview, WindowSwitcher | Compositor | Live scene sampling |
| AgentFeedback, ControlledWindowGuard | Compositor | Trusted Agent and Interaction Domain presentation |
| ScreenshotSelector and pickers, AppPicker, SecretPrompt, ConfirmPrompt, CapabilityPrompt | Compositor | Trusted consent and capture |
| HotZones | Compositor | Input-routing policy at output edges |

A component migrates when its commands and actions exist on the protocol or
the IPC, its embedded registration is deleted, and the
[verification contract](../dev/guides/verification/runtime-architecture.md) gates
hold for it.

The shell owns the Dock's persistent state (pins, order, edge) in
`$XDG_STATE_HOME/tessera/dock_state.json`, seeded once from `[dock]` in the
configuration it reads from the same path as the compositor; the compositor
no longer persists dock state. Chrome selection at build time moves with the
components: `tessera-shell-client` carries the `chrome-dock`, `chrome-pivot`
and `chrome-control-center` features, and the compositor's key bindings and
gestures for shell surfaces are unconditional.

Every migrated component answers `Chrome::input_region` with a region that
covers every point where it captures the pointer, checked by
`assert_input_region_covers_capture`. The application catalog (discovery,
icon decoding, the GPU icon cache and the change-detecting scan worker) lives
in `tessera_shell::catalog` and is used by both hosts, each on its own
device. On publication, always retire retained scenes before releasing
the old icon textures. Request compositor damage only when a participating
AppPicker, Vista or Reel draws from that catalog. An unrelated visible
component such as a hot zone does not consume those icons. Separate panels
submit their own surface damage.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-176] Shell Role Admission Is Endpoint-Bound`: only the client
  attached through `Server::connect_shell_client` can see `tessera_shell_v1`
  or obtain the panel role; a public-socket client, including one with the
  same UID, cannot. Enforced by
  `test_inv_shell_role_is_refused_to_public_clients`.
- `[INV-ARCH-177] A Retired Shell Generation Holds Nothing`: disconnecting or
  replacing the shell client removes its panel, reservation and keyboard
  focus before a replacement can bind. Enforced by
  `test_inv_shell_disconnect_retires_reservation_and_focus`.
- `[INV-ARCH-178] The Shell Client Host Links No Compositor Internals`:
  `tessera-shell-client` may not depend on `tessera-wayland`,
  `tessera-platform`, `tessera-composite` or `tessera`. Enforced by the
  `check-boundaries` capability edges in `xtask/dependency-policy.toml`.
- `[INV-ARCH-179] Shell Live Previews Name Only User-Controlled Windows`:
  the compositor no longer draws live previews for any shell request.
  The reserved handler ignores the array. The tests
  `panel_requests_preserve_released_opcodes_and_signatures` and
  `legacy_panels_keep_their_backdrop_format_and_never_get_new_surface_values`
  check the retained slot and earlier protocol versions.

## Consequences

### Positive

- Components move without a geometry rewrite: the client host is the same
  `Chrome` host on a different surface.
- A stopped or crashed shell cannot stall input, clients or presentation: its
  surface is one more client surface whose last committed buffer is reused.
- Shell actions inherit the IPC's admission, receipts, scopes and journal.

### Negative / Trade-offs

- The shell has one logical panel per primary output. Role version 3 can
  place a cropped translucent buffer with `set_buffer_rect`. A bounded Dock
  reuses a swapchain covering its painted area rounded outward to 120 logical
  pixels. These tile origins fall on a physical pixel at every Wayland
  fractional scale. The immutable display list is translated into that
  buffer. Pointer input, layout and hit testing stay in configured output
  coordinates, including input regions outside the painted pixels.
  Unbounded components and older protocol versions retain the output-sized
  allocation. The shell commits a null buffer when no component draws.
- The shell submits component damage in buffer pixels. An Optics build
  with incremental Vulkan presentation passes it to WSI on supported
  drivers. Panel role version 2 commits a conservative logical paint
  rectangle with the buffer. The server clips both sampling and damage
  to that rectangle and repairs old and new extents on changes. A staged
  buffer keeps its bounds pending until its acquire fence permits promotion.
  A new swapchain slot needs to initialize every pixel in the visible
  rectangle. Version 1 hosts and unbounded components use the full panel.
  WSI drivers without incremental presentation can still present a complete
  buffer. For a known-empty
  repaint, the shell activates the new input snapshot and commits changed
  role state without attaching a buffer. When painting, Optics supplies the
  pass scope, including the damage history the acquired image missed.
- Notifications posted before the shell connects are not toasted.

## Rejected Alternatives & Negative Knowledge

### Per-component surfaces through a private layer-shell (Rejected)

- **Why considered**: smaller buffers, precise per-surface damage, overlay
  plane candidates.
- **Why rejected**: every component paints in output coordinates with popups
  that cross component bounds. A per-surface model is a rewrite of all
  ordinary chrome and its hit testing, and it does not remove the need for a
  compositor-authoritative reservation and keyboard policy.

### Domain state and actions in the Wayland protocol (Rejected)

- **Why considered**: one connection per generation; requests die with it.
- **Why rejected**: it duplicates the IPC's snapshot, receipt, admission and
  journal semantics in a second, hand-rolled wire format. The panel carries
  only what concerns the panel itself or must be decided by the compositor:
  presentation commands, role facts the compositor's input policy follows,
  and the session transitions that pass compositor consent. Window,
  workspace, launch, notification, system and settings operations stay on
  the IPC, where the supervisor's kill of a stopped generation bounds what
  is in flight.

### Trust by PID, UID, executable path or app id (Rejected)

- **Why rejected**: a socket pair's peer credentials name its creator, a PID
  can be reused, and every same-UID process can claim a path or app id.

### Keep the toast in the compositor and move only large components (Rejected)

- **Why rejected**: the toast is the lowest-coupling surface and the cheapest
  proof of the whole boundary; deferring it defers the boundary.

## Verification

- `cargo test --locked -p tessera-wayland --lib shell` covers admission,
  global visibility, configure, reservation, keyboard focus, input routing,
  presentation commands, requests, double-buffered dock facts, preview
  filtering, opcode stability and generation retirement against the real
  server with a real client.
- `cargo test --locked -p tessera-ipc --lib` covers the `tessera-shell`
  scope's operations, its refused session commands, its executable binding,
  and version-gated event delivery.
- `cargo test --locked -p tessera-shell --lib input_region` checks that
  every migrated component's input region covers its pointer capture.
- `cargo test --locked -p tessera-tests --test e2e shell_client` runs the
  production `tessera-shell`: it docks and reserves its edge, survives
  `SIGSTOP` without holding the server, and retires cleanly.
- `cargo test --locked -p tessera --lib shell_client` covers supervision:
  descriptor inheritance, backoff, restart and shutdown.
- `cargo run --locked -p xtask -- check-boundaries` enforces the client's
  dependency edges.
- Nested and physical runs follow the
  [runtime verification contract](../dev/guides/verification/runtime-architecture.md).
