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

Sheet placement follows the configured Hot Zone
([ADR-0326](../../adr/0326-flexible-hot-zone-placement-and-overview-preview.md)).

## Composition

Control Center (`Super+S`) and Notifications (`Super+N`) open independently.
Both open at the upper right by default and shrink from 396 px to fit.
The active sheet gets the available height above the Dock. The other sheet
uses no space and has no hit targets.

- The header pairs account information with a read-only battery gauge, Settings,
  Lock and Power. On narrow sheets the gauge takes the account's second line.
  Hosts without a battery leave that space to the account.
- Wi-Fi and Bluetooth lead. Cast (shown when built with `--features miracast` or
  while a cast/virtual-display session is active; ADR-0338) shares the second row
  with Power profile, Do Not Disturb (crescent moon) and appearance (half-filled
  circle). When space is tight, the Cast tile moves its status into a tooltip.
  Detail pages replace the main page and its account header.
- Each slider sits between its icon and a fixed-width percentage. The
  microphone icon highlights live capture. Display and keyboard brightness
  share a row when both controls fit. A stepped keyboard backlight shows
  the name of its current hardware step. Its reading aligns with the audio
  percentage above it. The speaker's trailing chevron opens Sound for
  playback devices. The microphone's trailing chevron opens Microphone for
  capture devices. Each picker appears only when its own inventory offers a
  choice.
- Now playing follows available sliders. Only the centered tray stays pinned
  below the scroll area, with app names on hover and paging on overflow.
- Right-click the top edge's right-side (`at = 0.85`) zone for Notifications.
  Left-click opens Control Center. Hovering reveals both actions.
- Popups and history share the same card, spring and edge alignment.
  The newest five messages fit on a large output. Shorter outputs show
  fewer cards. Up to two inset card backs indicate older messages.
  History has a toolbar for navigation and clearing the full queue.
  Each card has its own dismiss button.

## Visual Language

- Control Center and Echo (notification history and banners) use the sheet role.
  It keeps the shell material and halves the floating panel shadow opacity.
  The 12 px blur and 3 px offset keep the shadow close to each card.
- A percentage ending a slider row sits 16 px inside the curved edge.
  A trailing chevron supplies part of that space inside its hit target.
- Rounded glyphs and semibold labels sit on tonal surfaces. Selected controls
  use the system accent. High contrast reinforces the edges.
- Icon buttons have accessible names and show tooltips after a short dwell.

## Icons and interaction

Follow the [shared asset rules](foundations/assets.md). Register original
chrome symbols in `tessera_design::icons` so every sheet uses the same geometry.

| Role | Glyph | Surface and interaction |
| --- | --- | --- |
| Header action | 18 px | 36 px plateless circular hit target; ink-only hover/press |
| Compact switch | 22 px | Rounded tile with a persistent accent when on |
| Audio mute | 19 px | 30 px plateless circular hit target; ink-only hover/press |
| Trailing disclosure | 16 px | 26 px plateless hit target on the chevron only (never wraps static readings) |
| Backlight step | 6 px high mark | Full row hit target per step, highlight confined to the mark |
| Previous and next | 19 px | 36 px plateless circular hit target; ink-only hover/press, inert when unavailable |
| Play or pause | 22 px | 40 px accent circle, show the available action |

- Draw line symbols on a 24 px grid with a 2 px stroke. Give open cuts round
  ends. A mute diagonal stays within the silhouette's optical bounds, with
  a visible gap to both halves. Use solid rounded shapes for transport controls
  to keep their direction legible at small sizes.
- **Restrained hover & press feedback**: Button-like tonal surfaces
  (quick-toggle tiles, detail power switches, action pills such as Cancel and
  Connect, and session strip buttons) keep their tonal surface **still on
  hover** (no fill wash or transient hover border), waking only their
  foreground glyph, label, or knob smoothly along `hover_t` and deepening on
  press. List rows apply a whisper-quiet neutral tint inside their contour on
  hover and deepen on press (`themes::control_center_feedback`). Inline icon
  actions (header actions, back, scan, disclosure chevrons, mute buttons,
  secondary transport controls, tray icons) **stay plateless** — transparent
  background at rest, hover, and press — communicating state purely through
  smooth foreground ink and opacity interpolation. Keep the glyph's semantic
  color, especially for live capture and selected switches. Keyboard focus
  retains its independent ring on every control.
- **Strict hit-target binding**: Bind click targets only to the actionable
  element itself; static readings (such as slider percentages) stay inert and
  separate from adjacent disclosure chevrons.
- Show the selected power profile in the tooltip and mark it in the session picker.
- Reserve 48 px for player artwork. Preserve the original colors of the cover
  or desktop icon. Keep the title on one line and the artist and player on
  another. The 120 px card includes two 12 px insets, 48 px of metadata,
  an 8 px gap and a 40 px transport row. Text truncation keeps the buttons
  inside the card.

## Motion

- Control Center owns its placement-aware reveal by reading `HotZonePolicy`
  via `ChromeUpdate::HotZones` ([ADR-0327](../../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md)).
- The reveal is a critically damped spring (no overshoot) driving opacity
  and a 24 px slide inward from the bound edge. Reduced motion snaps it.
- Every page sizes to its live content and clamps to the available height above
  the Dock, mounting a scroll viewport only when content overflows. Height
  changes across pages and live discovery updates animate on the same
  critically damped spring, clipped to the card's inner bounds, with vacated
  pixels retired across the swapchain window. Reduced motion snaps height.
- Navigating between the main page and detail pages plays a directional
  cross-fade and 14 px slide inside the clipped card bounds. Detail power
  switches slide their thumb and cross-fade their track on live toggles while
  snapping on page entry. The power session strip fades in as space opens.
- Hovering quick-toggle tiles, detail switches, action pills, and session
  buttons keeps their tonal surface still and smoothly wakes the resting glyph,
  label, or knob while preserving semantic accent colors; hovering list rows
  lifts their contour with a whisper-quiet neutral tint; press deepens the
  surface. Inline icon actions stay plateless and animate ink color.
- Keyboard steps cross-fade their highlight along the indicator spring.
- Tooltips appear after a 0.45 s dwell and leave at once.

## Cost

Damage covers the active body, halo and slide strip, rounded outward, plus
any tray popover. A four-frame retirement window repairs vacated pixels
after the reveal settles. The desktop stays visible beneath the sheet.
