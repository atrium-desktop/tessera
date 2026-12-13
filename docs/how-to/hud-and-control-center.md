# How to Read Status and Use the Control Center

Tessera has no status bar. The top of the screen belongs to windows, and status
appears only when you ask for it or when it changes: the Glance HUD on demand,
and transient readings when a value changes (ADR-0213, ADR-0214, ADR-0255).
Open Control Center for quick settings and the tray, or Notifications for message history.
Persistent settings live in the Settings application.

## Glance at Status

The Glance HUD is a small pill near the top centre of the screen. It shows the
time, your position among the output's workspaces, and the machine's Wi-Fi,
Bluetooth, battery, volume and Do Not Disturb state. A reading appears only
for hardware the machine reports. The HUD stays for about two seconds and
then fades. It never takes the pointer or the keyboard, and nothing on it can
be clicked.

Raise it any of three ways:

- Tap `Super` twice within 300 milliseconds without pressing another key or
  a pointer button in between. `Super` shortcuts and `Super`-drag are not
  affected.
- Switch workspaces with `Super+Left`, `Super+Right`, or a touchpad swipe.
  The HUD shows where you landed.
- Move the pointer against the middle of the top screen edge (the bottom edge
  when the Dock is on top). This Hot Zone can be moved or removed under
  [Settings → Hot Zones](../reference/settings.md#hot-zones).

To change a setting the HUD shows, open the Control Center.

## Read a Transient Reading

When a value changes on its own or in response to a hardware key — a battery
threshold, a wireless link, a peripheral connecting — a small reading appears
centred above the Dock for a couple of seconds and then leaves.

A reading draws a gauge for a level (battery, volume, brightness) and a headline
with an optional detail line otherwise. It cannot be clicked, never takes the
keyboard, and never stacks: a second change replaces the first reading rather
than adding to it. Nothing is lost when it leaves, because it was never history.

Battery reporting is graduated, because the thresholds are:

- every threshold **above the lowest** in `[battery] warn_at` raises a reading;
- the **lowest** threshold opens a modal barrier, because that is the crossing
  after which the machine suspends.

With the default `warn_at = [20, 5]` you get a reading at 20% and a barrier at
5%.

## Read Notification Popups

New messages appear at the top right by default, newest first. Move
Notifications to another edge in [Settings → Hot Zones](../reference/settings.md#hot-zones)
and popups follow it. A bottom-edge stack grows upward. Each popup stays for
three seconds and lets clicks pass through. Popups and notification history
use the same rounded cards and slide in from the same edge. Both respect
reduced motion. Opening history clears pending popups. Messages received
while history is open or Do Not Disturb is enabled go straight to history.

## Switch between Control Center and Notifications

Press `Super+S` for Control Center or `Super+N` for Notifications. You can
also use the last slot on the top edge or the top-right corner. Left-click
for Control Center and right-click for Notifications. Rest the pointer
there to see a reminder. The corner works on narrow screens too.

Only one sheet opens at a time. Use `Super+N` to switch from Control
Center to Notifications. The sliders button in Notifications takes you
back to Control Center. Switching sheets keeps your messages.

A four-finger swipe down or a press on the Dock's reading cell opens Control
Center. The tray stays pinned when the controls scroll on a short display.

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
- **Cast** opens the list of wireless displays.
- **Stay Awake** (coffee cup) keeps the screen on and the session unlocked
  when idle. The screen can still dim. Click again to restore the configured
  idle stages. The switch resets at the next session. Manual lock and
  low-battery warnings still work.
- **Do Not Disturb** (crescent moon) suppresses popups while keeping the list.
- **Dark Mode** (half-filled circle) switches the desktop color scheme.
- Continuous sliders show a percentage. Click the speaker
  or microphone icon to mute it. Hover over the icon to see its name.
  Click the audio percentage or its chevron to open the audio page.
- **Display** and **Keyboard** brightness share a row when both are available
  and fit. Stepped keyboard backlights show a mark for each supported level
  and the name of the current step.
- **Now playing** shows the title, artist and player, with previous,
  play or pause, and next controls. A player that supplies no usable
  local or embedded cover uses its desktop icon.

For the full set of session modes, including keeping a locked display on,
see [Locking and Idle](lock-and-idle.md#choose-a-session-power-mode).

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

The audio page shows the current input device above the microphone slider
when the sound server reports its name (ADR-0216). Click the microphone
icon to mute capture independently of playback.

Below the fader, the **Inputs** list appears when the server reports more than
one microphone — the built-in array, a headset mic, a USB microphone or
interface, a connected Bluetooth headset. Clicking another row asks the server to
route new capture streams there; the check mark moves only once the server says
it did.

When a program holds a microphone open, the microphone icon turns red.
Hover over it to see **Microphone in use**. The same message stays visible
at the top of the audio page until capture ends. Recording only the sound
from a window leaves this indicator off.

From a terminal, `tessera system status` prints the capture level, the server's
mute, and whether anything is recording, and `tessera system mic-mute`,
`tessera system mic-volume <level>`, and `tessera system audio-input <name>`
apply the same changes.

## Manage Wireless Networks (Wi-Fi)

The Wi-Fi tile's chevron opens the network page (ADR-0162, ADR-0167):

- **Expand Details**: Click the chevron (`>`) on the Wi-Fi tile to reveal the inline network list. Discovered access points sort by signal strength with normalized signal indicators and radio band badges (`2.4 GHz` or `5 GHz`).
- **Scan**: Click the refresh button (`↻`) in the header row to trigger an active channel scan through the host wireless daemon (`iwd`).
- **Connect**: Click an open or saved network to associate immediately. Clicking an unconfigured secured network opens an inline passphrase field; typing the passphrase and pressing `Enter` or clicking **Connect** delivers credentials through the native D-Bus agent.
- **Forget Saved Profile**: Saved networks display an inline **Forget** button. Activating it purges credentials and profiles from `/var/lib/iwd/`. If actively connected, the link disconnects immediately.
- **Auto-Connect Toggle**: Saved profiles provide an **Auto** toggle pill. Disabling it prevents the daemon from automatically connecting when in range (useful for metered mobile hotspots).
- **Radio Power**: The header switch enables or disables the wireless radio interface without discarding configured networks.

## Manage Bluetooth Devices

The Bluetooth tile's chevron opens the device page (ADR-0175):

- **Expand Details**: Click the chevron (`>`) on the Bluetooth tile to reveal the inline device list. Connected peripherals sort first, then paired ones, then in-range-only discoveries.
- **Scan**: Click the refresh button (`↻`) in the header row to start a bounded (20-second) discovery scan through the host Bluetooth daemon (BlueZ). Discovery auto-stops when the window closes.
- **Connect / Disconnect**: Click a device to connect; the connected device shows a **Disconnect** button. Connecting to a trusted, already-paired device re-establishes its link.
- **Pair**: An in-range, unpaired device offers a **Pair** button. Pairing trusts the peripheral so BlueZ may reconnect it automatically on proximity.
- **Forget**: A paired device offers **Forget**, which removes its host-side pairing keys. If it is connected, the link drops immediately.
- **Radio Power**: The header switch powers the adapter on or off through the host Bluetooth daemon. Devices are not forgotten when the radio is off.

One detail page shows at a time, below the header. **Back** or `Escape` returns to the controls; reopening the sheet always starts on the controls.

## Edit Persistent Settings

Persistent settings — displays, input, power, appearance, the Dock,
hot zones and accessibility — live in the **Settings** application. Open it from the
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
