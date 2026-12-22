# Control Center Component (`tessera-shell::components::control_center`)

Control Center hosts the shared modal grab. The sibling `notifications`
module owns history and transient banners. Each sheet opens independently
at its configured edge ([ADR-0308](../../../../../docs/adr/0308-adaptive-hot-zones-and-notification-placement.md)).

## Scope

The sheet is the display-and-control surface for desktop-computer behavior
([ADR-0115](../../../../../docs/adr/0115-command-panel-desktop-behavior-scope.md)):
sound, displays, network and Bluetooth, power, the session, notifications, the
tray, and the user's persona. The scope test is the user's computer, not this
compositor. Compositor mechanism — window-tree internals, IPC state,
introspection — stays in the CLI and MCP.

Persistent settings are out of scope. They belong to the standalone Settings
application
([ADR-0238](../../../../../docs/adr/0238-settings-is-a-standalone-application-behind-its-own-scope.md)),
which the header's gear opens. The one exception is the Dark Mode tile: the
color scheme is a daily control, so the tile commits a complete
desktop-preferences transaction built from the last settings snapshot, and
does nothing before that snapshot arrives.

## Layout

Each sheet is up to 396 px wide and sized to its own content within the
reserved edges. Only the active sheet contributes a body to the frame.

**Controls card**, top to bottom:

- **Header** — the persona disc (photo, live VRM, or initials; shared with the
  lock screen), display name, and `@user · host`, battery gauge, Settings, Lock, and
  Power icon buttons with tooltips. Power discloses a session strip —
  Suspend, Restart, Power off — and every action leaves through the
  system-level confirmation.
- **Toggles** — Wi-Fi and Bluetooth (with disclosures to their pages), Cast
  (opens the receiver list), Power profile (session picker), Do Not Disturb, and Dark Mode.
- **Faders** show an icon, a track and one percentage on the same line.
  The microphone icon highlights live capture. Stepped backlights get
  one mark per level and a named reading (ADR-0168). Display and keyboard brightness share a row unless the
  panel is narrow or the keyboard needs five steps. The microphone keeps
  its own mute (ADR-0216).
- **Now playing** shows MPRIS metadata and transport controls. The worker
  decodes local or embedded cover art, retaining one cover. The render
  pre-pass uploads changed artwork. The application catalog supplies the
  desktop icon when the cover is unavailable.
- **Tray** — StatusNotifierItem icons pinned to the card's bottom edge, paged
  when they overflow (ADR-0221); right-click opens the dbusmenu popover above
  the icon.

Wi-Fi, Bluetooth, Sound, and Cast replace everything below the header with a
detail page that has a Back button. Entering a page starts its scan; leaving
Cast stops discovery; leaving Wi-Fi drops a half-typed passphrase.

**Notifications** opens a toolbar beside the newest messages. The shared
`notifications` module draws the same app icon, sender, summary and first body
line for banners and history. It fits up to five cards and two inset backs
within the reserved edges. Scroll or use the arrows to reach older messages.
The × on each card dismisses one message. **Clear all** includes hidden entries.

## Interaction

`Super+S` toggles Control Center and `Super+N` toggles Notifications.
The top edge's right-of-center (`after`) slot opens Control Center on left-click and Notifications on
right-click. The sliders button in Notifications returns to Control Center.
Switching resets detail pages, tray popovers and session controls.
A four-finger swipe down opens controls. A swipe up, a press outside the
sheet or the active binding closes it. Escape dismisses the innermost layer
first. The tray and media workers wake the shell when their snapshots change.

## Rendering

The active sheet uses the shell material and a critically damped fade with
a 24 px slide. Damage includes its body, elevation halo and slide, plus any
open tray popover. A four-frame retirement window repairs the vacated pixels
after the reveal settles (ADR-0227).

## Boundaries

The component owns presentation and interaction state only. Snapshots arrive
through the `Chrome` trait; intents leave through `ChromeEvents` (system
actions, the scheme transaction, dismissed notifications, lock, launching
Settings) and the shared tray command channel. It has no D-Bus, Wayland, or
process authority of its own.
