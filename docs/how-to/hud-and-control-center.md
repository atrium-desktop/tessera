# How to Read Status and Use the Control Center

Tessera has no status bar. The top of the screen belongs to windows, and status
appears in Skylight only when you ask for it or when something changes
(ADR-0213, ADR-0214, ADR-0312).
Open Control Center for quick settings and the tray, or Notifications for message history.
Persistent settings live in the Settings application.

## Skylight Status

All floating status appears in one place: Skylight, at its Hot Zone
mount. By default that is the middle of the top screen edge, or the bottom
edge when the Dock is on top. Move or remove it under
[Settings → Hot Zones](../reference/settings.md#hot-zones) and Skylight
follows. Nothing stays on screen while nothing is happening.

With several monitors, Skylight and the rest of the desktop's chrome are on
the primary one, and it reports that screen's workspace.

Skylight grows out of that edge in one of two forms, never both at once.

### Moments

When something changes, Skylight shows a single reading for about two seconds
and then folds away:

- a hardware key or a host change: volume, brightness, a wireless link, a
  Bluetooth peripheral, the audio output, with a bar for levels;
- the workspace changing on the screen Skylight is on, however it was switched
  (a key, a swipe, Overview, a script): "Workspace 2/4" with a dot per
  workspace;
- the battery crossing a `[battery] warn_at` threshold (see below).

A moment cannot be clicked and never takes the keyboard. A newer moment
replaces the current one, so two volume steps are one reading.

### The card

Click Skylight's Hot Zone at the screen edge, or tap `Super` twice within 300
milliseconds without pressing another key or a pointer button in between
(`Super` shortcuts and `Super`-drag are not affected). The Hot Zone never
opens on hover, so passing the pointer along the edge does nothing. The card
shows:

- the time and date;
- one dot per workspace, the current one filled (more than nine read as a
  count);
- icons only for readings that are not normal: Wi-Fi (dimmed when off or not
  connected), a connected Bluetooth device (headphones for audio), muted
  sound, Do Not Disturb;
- the battery: an icon-only gauge (green fill with a charging bolt while
  charging) and percentage on the first row ([ADR-0327](../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md)).
  On a laptop with two batteries the reading covers both.

The card behaves like a menu: it stays open until you click anywhere outside
it, click the Hot Zone again, or tap `Super` twice. Opening Pivot, the Control
Center, Notifications or Overview closes it. That first click outside
only closes the card. Typing keeps going to your window while the card is
open. Click the card itself to open the Control Center, where every reading
has its control.

If something changes while the card is open, such as a volume key, the
reading appears at the bottom of the card for a moment instead of closing it.

### See when something is recording, listening, or controlling the desktop

While the screen is recorded or cast, an application captures audio, or an
agent holds ephemeral desktop control, a small capsule sits **centered on
Skylight's Hot Zone mount** as Skylight's non-collapsed resting state
([ADR-0313](../adr/0313-privacy-indicator-outranks-every-presentation.md),
[ADR-0327](../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md)):

| Indicator | Meaning |
|-----------|---------|
| Red dot | The screen is being recorded or cast. |
| Orange dot | An application is using the microphone. |
| `AI • Esc` | Ephemeral desktop control is active (press `Escape` to pause). |

When Skylight opens (as a moment or card), it morphs smoothly out of the
resting privacy capsule and reserves a mount-aligned slot so the capsule stays
unoccluded inside the expanded body. The capsule stays for as long as the
activity lasts and goes away when it ends. It shows over fullscreen windows and
prompts, cannot be clicked or dismissed, and appears in screenshots and
recordings. To stop it, stop the capture (or revoke a persisted ScreenCast
grant in **Settings → Privacy**); the Control Center's audio page names the
microphone that is live. A microphone opened between status probes can take up
to 30 seconds to appear (ADR-0313, ADR-0216).

### Low battery

Battery warnings follow `[battery] warn_at` and nothing else:

- every threshold **above the lowest** raises a moment;
- the **lowest** threshold opens a modal barrier, because that is the crossing
  after which the machine suspends.

With the default `warn_at = [20, 5]` you get a moment at 20% and a barrier at
5%.

## Read Notification Popups

New messages appear under the top edge's right-side (`at = 0.85`) zone by default, newest first. Move
Notifications to another edge in [Settings → Hot Zones](../reference/settings.md#hot-zones)
and popups follow it. A bottom-edge stack grows upward. Each popup stays for
three seconds and lets clicks pass through. Popups and Echo (notification history)
use the same rounded cards and slide in from the same edge. Both respect
reduced motion. Opening history clears pending popups. Messages received
while history is open or Do Not Disturb is enabled go straight to history.

## Switch between Control Center and Notifications

Press `Super+S` for Control Center or `Super+N` for Notifications. You can
also use the top edge's right-side (`at = 0.85`) zone. Left-click
for Control Center and right-click for Notifications. Rest the pointer
there to see a reminder.

Only one sheet opens at a time. Use `Super+N` to switch from Control
Center to Notifications. The sliders button in Notifications takes you
back to Control Center. Switching sheets keeps your messages.

A four-finger swipe down also opens Control Center. The tray stays pinned
when the controls scroll on a short display.

Press the active shortcut again, swipe up with four fingers, or click outside
to close the sheet. `Escape` first dismisses a tray menu, power menu or detail
page if one is open.

Bind a different key with a `[[keybind]]` entry whose action is
`control_center`:

```toml
[[keybind]]
mods = ["super"]
key = "d"
action = "control_center"
```

For development, open it at startup with
`TESSERA_PREVIEW=control-center cargo run -p tessera`, and post sample
notifications with `tessera notification send "Summary" "Body"`.

## Use the Header

The header shows your avatar (a photo, a live 3D VRM model, or your
initials), display name, and `@user · host`. On battery-powered devices the
gauge shows the charge percentage. Hover over it for charging and power
saver details. On narrow displays it takes the place of the account line.

- **⚙ Settings** opens the Settings application and closes the sheet.
- **🔒 Lock** locks the session.
- **⏻ Power** reveals **Suspend**, **Restart**, and **Power off**. Each asks
  for confirmation before anything happens.

Hover a button to see its name.

## Adjust Quick Settings

- **Wi-Fi** and **Bluetooth** tiles toggle their radio; their chevron opens
  the network or device list.
- **Cast** opens the list of wireless displays (shown only when built with
  optional Miracast support or when a cast stream / virtual display is active;
  [ADR-0338](../adr/0338-optional-miracast-module.md)).
- **Power profile** opens the list of profiles for this session.
- **Do Not Disturb** (crescent moon) suppresses popups while keeping the list.
- **Dark Mode** (half-filled circle) switches the desktop color scheme.
- Continuous sliders show a percentage. Click the speaker
  or microphone icon to mute it. Hover over the icon to see its name.
  Click the disclosure chevron beside a slider to open its **Sound** or
  **Microphone** device picker (the percentage reading itself is static).
- **Display** and **Keyboard** brightness share a row when both are available
  and fit. Stepped keyboard backlights show a mark for each supported level
  and the name of the current step.
- **Now playing** shows the title, artist and player, with previous,
  play or pause, and next controls. A player that supplies no usable
  local or embedded cover uses its desktop icon.

For profile settings and login defaults,
see [Locking and Idle](lock-and-idle.md#choose-a-session-power-profile).

## Choose the Audio Output

The sound slider's chevron opens the output picker (ADR-0215). Its rows are the
outputs the sound server itself reports — built-in speakers, headphones, HDMI
ports, USB interfaces, connected Bluetooth headsets — with a check mark on the
one playback currently goes to. Clicking another row asks the server to move
playback there.

The picker is a live view, not a saved preference. The default marker moves only
after the server confirms the switch, so a stream that pins its own target keeps
playing where it is and the Control Center shows that instead of claiming the
move.
Use it when the automatic policy picked the wrong device on purpose — a Bluetooth
headset connecting while you are showing something to the room, for example. The
headset stays connected; only the routing moves.

When no sound server answers, the disclosure is absent rather than opening an
empty page. From a terminal, `tessera system status` lists the same inventory and
`tessera system audio-output <name>` applies the same switch.

## Choose the Microphone and See When It Is Live

The microphone slider's chevron opens the **Microphone** detail page
(ADR-0216). Click the microphone icon on the main controls or the detail page
to mute capture independently of playback.

The **Inputs** list appears when the server reports more than one microphone —
the built-in array, a headset mic, a USB microphone or interface, a connected
Bluetooth headset. Clicking another row asks the server to route new capture
streams there; the check mark moves only once the server says it did.

When a program holds a microphone open, the microphone icon turns red.
Hover over it to see **Microphone in use**. The same message stays visible
at the top of the **Microphone** page until capture ends. Recording only the
sound from a window leaves this indicator off.

From a terminal, `tessera system status` prints the capture level, the server's
mute, and whether anything is recording, and `tessera system mic-mute`,
`tessera system mic-volume <level>`, and `tessera system audio-input <name>`
apply the same changes.

## Manage Wireless Networks (Wi-Fi)

The Wi-Fi tile's chevron opens the network page (ADR-0162, ADR-0167):

- **Expand Details**: Click the chevron (`>`) on the Wi-Fi tile to reveal the inline network list. Discovered access points sort by signal strength with normalized signal indicators and radio band badges (`2.4 GHz` or `5 GHz`).
- **Scan**: Click the refresh button (`↻`) in the header row to trigger an active channel scan through `tessera-networkd` (which bridges to Kestrel or NetworkManager; [ADR-0242](../adr/0242-networkmanager-owns-station-networking-behind-a-neutral-service.md)).
- **Connect**: Click an open or saved network to associate immediately. Clicking an unconfigured secured network opens an inline passphrase field; typing the passphrase and pressing `Enter` or clicking **Connect** delivers credentials through `tessera-networkd`.
- **Forget Saved Profile**: Saved networks display an inline **Forget** button. Activating it removes the saved network profile through the active network backend. If actively connected, the link disconnects immediately.
- **Auto-Connect Toggle**: Saved profiles provide an **Auto** toggle pill. Disabling it prevents the daemon from automatically connecting when in range (useful for metered mobile hotspots).
- **Radio Power**: The header switch enables or disables the wireless radio interface without discarding configured networks.

## Manage Bluetooth Devices

Bluetooth runs through the supervised `tessera-bluetoothd` companion daemon
([ADR-0339](../adr/0339-out-of-process-bluetooth-service.md)), which bridges to
BlueZ on the system bus. The panel shows **Unavailable** until the daemon
reports an adapter. It retries automatically when the service starts late or
the adapter is unplugged. Preview sessions use simulated devices.

The Bluetooth tile's chevron opens the device page (ADR-0175).

- **Expand Details**: Click the chevron (`>`) on the Bluetooth tile to reveal the inline device list. Connected peripherals sort first, then paired ones, then in-range-only discoveries.
- **Scan**: Click the refresh button (`↻`) in the header row to start a bounded (20-second) discovery scan through `tessera-bluetoothd` (BlueZ). Opening the page with Bluetooth on also starts a scan. Tessera releases its discovery session after 20 seconds.
- **Connect / Disconnect**: Click a device to connect; the connected device shows a **Disconnect** button. Connecting to a trusted, already-paired device re-establishes its link.
- **Pair**: An in-range, unpaired device offers a **Pair** button. After pairing, Tessera marks the device trusted. PIN entry and confirmation require a registered system pairing agent.
- **Forget**: A paired device offers **Forget**, which removes its host-side pairing keys. If it is connected, the link drops immediately.
- **Radio Power**: The header switch powers the adapter on or off through `tessera-bluetoothd`. Devices are not forgotten when the radio is off.

One detail page shows at a time, replacing the main page and its account header with its own navigation bar. **Back** or `Escape` returns to the controls; reopening the sheet always starts on the controls.

## Edit Persistent Settings

Persistent settings — displays, input, power, appearance, sound, the Dock,
hot zones, accessibility, users, and privacy — live in the **Settings** application. Open it from the
header's ⚙ button, the launcher, or a terminal (`tessera-settings display`).
See the [Settings Reference](../reference/settings.md).

## Activate a Tray Item

Hover a tray icon at the bottom of Control Center to see the app name.
Left-click to activate the app or open its menu if it requests menu-only
interaction. Right-click to open the context menu. Apps without a menu
receive a secondary click.

When the icons exceed the row, the lane paginates: the chevron at each end
turns one whole page, and the chevron at an end you cannot reach (the leading
one on the first page, the trailing one on the last) is drawn dimmed and
refuses the press — it says "there is nothing further this way" rather than
pretending to be a live control. Turning the page closes an open context menu,
since the cell it belonged to is no longer on screen.

## Dismiss Notifications

Press `Super+N` to read messages, newest first. Each card shows the app,
summary and first body line. Up to five cards appear at once. Inset cards
underneath the last message indicate more entries. Scroll, press the up or
down arrow key, or use the header arrows to page through history.

Click **×** to dismiss one message or **Clear all** to dismiss every message,
including those outside the visible stack. Messages stay for up to an hour.

Four-finger swipes are compositor-owned and never reach applications. See
[System Shortcuts](../reference/keyboard-shortcuts.md) for the complete
shortcut and gesture reference.
