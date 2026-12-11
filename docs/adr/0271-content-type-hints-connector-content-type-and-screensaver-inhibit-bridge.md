---
id: ADR-0271
title: "Content-type hints, modeset-free connector content type, and the ScreenSaver inhibit bridge"
status: accepted
date: 2026-11-28
scope: wayland/protocol, composite/presentation, platform/drm, runtime, idle, ipc/scopes
superseded_by: null
negative_knowledge: true
---

# 0271. Content-Type Hints, Modeset-Free Connector Content Type, and the ScreenSaver Inhibit Bridge

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Amends: [ADR-0128](0128-peer-identity-bound-built-in-scopes-and-capture-indicator.md)
  (a sixth built-in scope, `tessera-idle`, holding only `IdleInhibit`),
  [ADR-0207](0207-compositor-dbus-isolation-and-prebaked-cursor-strategy.md)
  (the session-bus `org.freedesktop.ScreenSaver` service lives in the idle
  daemon; the compositor stays D-Bus-free)
- Amended by: [ADR-0304](0304-fail-closed-authorization-reaches-every-first-party-client.md) — *Fail-closed IPC authorization reaches every first-party client*: the idle scope also holds `ControlBacklight` to power the displays

---

## Context and Problem Statement

Two gaps remained around "what is on screen and should it stay on":

1. **Content type.** Games, video players, and photo viewers declare their
   content through `wp_content_type_v1`. Tessera did not implement the
   protocol, so HDMI/DP sinks never received the connector `content type`
   signal that lets a TV engage Game Mode (low latency) or a cinema picture
   mode, and later presentation policy (adaptive sync) had no content input.
2. **D-Bus idle inhibition.** Browsers, Electron apps, and media players
   often inhibit idle through the session-bus `org.freedesktop.ScreenSaver`
   interface instead of `zwp_idle_inhibit_manager_v1`. Outside a full desktop
   environment nothing serves that name, so those calls fail and the screen
   blanks during playback.

Changing the connector `content type` is not free: i915 treats it like
`Colorspace` and marks the CRTC `mode_changed`, so applying it requires an
`ALLOW_MODESET` commit. Some sinks blank briefly on a modeset.

## Decision Drivers

- A content hint must never cost a visible blank.
- The input to a modeset-class property must be stable, not flip per frame.
- The compositor process links no D-Bus (ADR-0207), and every IPC authority
  is a fail-closed allowlist bound to process identity (ADR-0128).
- An inhibitor must not outlive its holder.

## Considered Options

- **Content type**: (A) resolve per output from the fullscreen window that
  owns it, and apply only when no modeset is needed; (B) resolve from the
  direct-scanout candidate; (C) force a modeset on every change.
- **ScreenSaver**: (D) a bridge in `tessera-idle` that forwards to one
  connection-scoped compositor inhibitor through a dedicated built-in scope;
  (E) honor the cookies inside `tessera-idle` only, by disarming its timers;
  (F) serve the name from the compositor.

## Decision Outcome

Chosen options: A and D.

### `wp_content_type_v1`

The global is advertised at v1. `set_content_type` and `destroy` write a
pending value and `wl_surface.commit` applies it (`destroy` means `none`,
with double-buffering). When the surface dies first, the object becomes inert
and later requests are ignored. A second object for the same surface is
`already_constructed`. A value outside the protocol enum is a protocol error
(`wl_display.invalid_method`), not a silent `none`. The committed types of a
window's mapped surfaces fold into `Window::content_type` with precedence
game > video > photo > none, so a video subsurface marks the window as video.
The value is part of the window signature, so a commit that changes only the
type still refreshes the snapshot.

### Per-output content type

`tessera_composite::presentation::output_content_type` returns the type of
the topmost non-minimized fullscreen window covering the whole output, and
otherwise `none`. A video in an ordinary window does not turn the desktop into
"cinema". The rule ignores the direct-scanout decision, which flips whenever
the cursor or chrome appears. The runtime re-resolves on window-signature or
output changes, keeps the result in `output_content_types` (the input for
adaptive-sync policy), and pushes changes to the host.

### Connector `content type`

The DRM backend harvests the connector `content type` enum (usually
HDMI-only) and maps none → "No Data", photo → "Photo", video → "Cinema", and
game → "Game". A value the driver does not expose degrades to "No Data", never
to another type. Each output tracks `wanted` and `written` values. Every
primary commit restates `written`, and a modeset commit writes `wanted`. A
change is first offered to the kernel as a connector-only `TEST_ONLY`
*without* `ALLOW_MODESET`. If accepted, it becomes `written` and rides the next
ordinary commit. If refused, it waits for the next modeset that happens for
another reason. The first modeset of a session writes the wanted value, which
clears whatever a previous session left on the connector.

### ScreenSaver bridge

`tessera-idle` serves `org.freedesktop.ScreenSaver` on the session bus at
both `/org/freedesktop/ScreenSaver` and `/ScreenSaver`:

- `Inhibit` returns a non-zero cookie.
- `UnInhibit` releases a cookie only for the peer that holds it.
- `GetActive` is always `false` and `GetActiveTime` is 0, because the
  compositor owns blanking.
- `SimulateUserActivity` forwards to the compositor via
  `Request::SimulateUserActivity` under the same `tessera-idle` scope
  (`ActorCapability::IdleInhibit`), resetting the Wayland `ext-idle-notify-v1`
  inactivity timers without widening scope authority.
- `Lock` goes through the daemon's secure-lock path.
- `NameOwnerChanged` departures release every cookie the departed peer held,
  and losing the bus releases all cookies.

While any cookie is live, the daemon holds one IPC connection under the new
built-in scope `tessera-idle` and calls `SetIdleInhibit(true)`. Releasing
means dropping that connection, so a crashed daemon never leaves the session
inhibited. The daemon checks the held connection each maintenance tick
(`Client::peer_closed`, a non-blocking peek). If the compositor closed the
connection, the daemon re-establishes the inhibitor immediately instead of
losing it silently. The scope grants exactly `IdleInhibit`. Its executable allowlist
is `tessera-idle` in `/usr/bin`, `/usr/libexec`, and `/usr/local/bin`, plus
the trusted sibling binary the compositor itself spawns.
`--no-screensaver` disables the bridge.

### Idle-inhibitor visibility under scanout and overlay

`idle_inhibitor_is_active` requires a mapped surface whose root window is
workspace-visible and seat-controlled. None of those depend on how the frame
is presented, so a direct-scanout or overlay-offloaded inhibiting surface
behaves exactly like a composited one. No change was needed.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-165] A Content Type Never Forces a Modeset.` The connector
  `content type` changes only through a connector-only `TEST_ONLY` without
  `ALLOW_MODESET`, or inside a modeset that happens for another reason;
  ordinary commits restate the accepted value.
  **Enforcement:** `test_inv_arch_165_only_a_modeset_carries_an_unproven_value`
  and `test_inv_arch_165_content_types_map_to_kernel_values`.
- `[INV-ARCH-166] Only a Fullscreen Owner Sets an Output's Content Type.`
  **Enforcement:**
  `test_inv_arch_166_only_a_fullscreen_owner_sets_the_output_content_type`.
- `[INV-ARCH-167] ScreenSaver Inhibitors Are Owner-Bound and Die With Their
  Holder.` Cookies are released only by their owner, by the owner leaving the
  bus, or by the bus being lost; the compositor inhibitor is connection-scoped
  to the daemon.
  **Enforcement:** `test_inv_arch_167_screensaver_cookies_are_owner_checked`,
  `test_inv_arch_167_a_vanished_peer_releases_all_of_its_cookies`, and
  `test_inv_arch_167_inhibit_cookie_lifecycle_and_disconnect_cleanup`
  (private `dbus-daemon`).
- Protocol behavior is covered by
  `content_type_is_double_buffered_tree_resolved_and_cleaned_up` and
  `content_type_rejects_unknown_enum_values` (probe client, `--ignored`).

## Rejected Alternatives & Negative Knowledge

### (B) Drive content type from direct scanout
- **Why considered**: Direct scanout is exactly when a client owns the output.
- **Why rejected**: The scanout decision changes whenever the pointer, a
  notification, or chrome appears. Feeding a modeset-class property from it
  would toggle a TV's picture mode or blank a screen on every such change.

### (C) Force a modeset for every content type change
- **Why considered**: It applies the hint immediately on every driver.
- **Why rejected**: A hint must not blank the display. Deferring to the next
  natural modeset loses nothing important.

### (E) Honor ScreenSaver cookies inside `tessera-idle` only
- **Why considered**: It needs no new IPC authority.
- **Why rejected**: It creates a second source of truth. The compositor's
  inhibited state and every other `ext-idle-notify` client would ignore D-Bus
  inhibitors. The new scope is a single operation pinned to a process the
  compositor already spawns.

### (F) Serve the name from the compositor
- **Why rejected**: ADR-0207 forbids D-Bus in the display server.

### Do not infer idle inhibition from content type
- `wp_content_type_v1` is a presentation hint; the protocol does not say a
  game or video wants the screen kept on. Games inhibit through
  `zwp_idle_inhibit_manager_v1` or ScreenSaver. Gamepad input never reaches
  the compositor (games read evdev directly), so treating "game" as activity
  would keep idle screens on indefinitely.

## Consequences

### Positive
- TVs and monitors that honor HDMI content type can switch picture modes for
  fullscreen games and video without a blank.
- D-Bus-only inhibitors (browsers, Electron, players) keep the screen on and
  are released reliably when their caller exits.
- Adaptive-sync policy gets a stable per-output content input.

### Negative / Trade-offs
- On drivers that require a modeset for the property, a content type change
  waits for the next modeset, which on a stable desktop may be the next
  session or hotplug.
- `GetActive` and the screensaver signals are minimal; Tessera has no
  separate screensaver to report.
- `tessera-idle` now owns a well-known session-bus name; under a desktop
  environment that already serves it, the daemon queues behind that owner.
