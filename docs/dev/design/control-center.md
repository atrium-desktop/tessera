# Control Center

The Control Center is the display-and-control surface for desktop-computer
behavior
([ADR-0115](../../adr/0115-command-panel-desktop-behavior-scope.md)): sound,
displays, network and Bluetooth, power, the session, the tray,
and the user's persona. A surface belongs when its subject exists on any
desktop computer regardless of the compositor. Compositor mechanism stays in
the CLI and MCP, and persistent settings live in the Settings application
([ADR-0238](../../adr/0238-settings-is-a-standalone-application-behind-its-own-scope.md)).
Every proposed control justifies itself against this scope.

Sheet placement follows the configured edge
([ADR-0308](../../adr/0308-adaptive-hot-zones-and-notification-placement.md)).

## Composition

Control Center (`Super+S`) and Notifications (`Super+N`) open independently.
Both open at the upper right by default and shrink from 396 px to fit.
The active sheet gets the available height above the Dock. The other sheet
uses no space and has no hit targets.

- The Control Center header pairs account information with Notifications,
  Settings, Lock and Power. The bell highlights when history has entries.
- Connectivity tiles lead, followed by available sliders and any active media.
  Each slider sits between its icon and a fixed-width percentage. The
  microphone icon highlights live capture. Display and keyboard brightness share a row when
  both controls fit. Detail pages replace the controls below the header.
- The footer shows the host battery reading and explains the current idle
  mode. Its summary collapses first on short outputs. The selector stays
  above a centered tray with app names on hover and paging on overflow.
- Right-click the last top-edge slot or the top-right corner for Notifications.
  Left-click opens Control Center. Hovering reveals both actions.
- Popups and history share the same card, spring and edge alignment.
  The newest five messages fit on a large output. Shorter outputs show
  fewer cards. Up to two inset card backs indicate older messages.
  History has a toolbar for navigation and clearing the full queue.
  Each card has its own dismiss button.

## Visual Language

- Control Center, notification history and banners use the sheet role.
  It keeps the shell material and halves the floating panel shadow opacity.
  The 12 px blur and 3 px offset keep the shadow close to each card.
- A percentage ending a slider row sits 16 px inside the curved edge.
  A trailing chevron supplies part of that space inside its hit target.
- Rounded glyphs and semibold labels sit on tonal surfaces. Selected controls
  use the system accent. High contrast reinforces the edges.
- Icon buttons have accessible names and show tooltips after a short dwell.

## Motion

- The reveal is a critically damped spring (no overshoot) driving opacity
  and a 24 px slide inward from the bound edge. Reduced motion snaps it.
- Segmented controls cross-fade their highlight along the shared
  under-damped indicator spring.
- Tooltips appear after a 0.45 s dwell and leave at once.

## Cost

Damage covers the active body, halo and slide strip, rounded outward, plus
any tray popover. A four-frame retirement window repairs vacated pixels
after the reveal settles. The desktop stays visible beneath the sheet.
