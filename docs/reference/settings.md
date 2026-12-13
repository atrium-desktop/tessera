# Settings Reference

Persistent settings are edited in **Settings** (`tessera-settings`), a
standalone application that talks to the compositor over IPC. The Control
Center holds daily live controls only; its gear opens Settings.

## Access

| Action | Result |
|--------|--------|
| Control Center gear (`Super+S`, then ⚙) | Open Settings |
| `tessera-settings` | Open Settings |
| `tessera-settings PAGE` | Open Settings on one page, for example `tessera-settings display` |
| Launcher entry **Settings** | Open Settings |

Only one Settings window runs per session: a later invocation switches the
open window to its page and raises it. `Ctrl+F` focuses search, `Enter` in
search opens the first result, and `Escape` clears the search. Text fields use
the standard Wayland clipboard: `Ctrl+C` and `Ctrl+X` publish the selection,
and `Ctrl+V` pastes from any other client.

## Pages

| Page | Category | Apply behavior | Backend |
|------|----------|----------------|---------|
| `display` | Hardware | 15-second preview, then explicit Keep changes | Tessera output model and direct DRM backend: default topology, automatic/extend/mirror role, mode, scale, primary, arrangement |
| `input` | Hardware | Instant | Tessera input policy and libinput backend (keyboard repeat, mouse and touchpad) |
| `power` | System | Explicit Apply button | Tessera idle policy, session lock, output power, and logind sleep |
| `appearance` | Personalization | Explicit Apply button | Tessera desktop preferences and portal projection |
| `dock` | Personalization | Instant | Tessera `[dock]` configuration |
| `hot-zones` | Personalization | Explicit Apply button | Tessera [hot zone bindings](config.md#hot-zones) |
| `accessibility` | Personalization | Instant | Tessera accessibility preferences |
| `users` | System | Explicit | Not available yet; needs an AccountsService and authorization adapter |
| `window-rules` | System | Explicit | Not available yet; needs a revisioned window-rule backend |

Pages without a backend stay listed and say so, so the page set does not
change shape with the build. Search matches each page's title, its id, and
its keywords.

## Hot Zones

Open **Settings → Hot Zones** or run `tessera-settings hot-zones`.
Choose an edge and position, or choose a corner. Set **Main action** to
**Unassigned** to let clicks pass through and disable hover at that spot.
A click binding can have a different **Right-click action**. Hover
bindings perform one action after a dwell.

The default **Top → End** and **Top right** bindings open Control Center
on left-click and Notifications on right-click. To move Notifications
and its popups together, assign Notifications as the main action at the
desired position. The first main assignment determines placement, followed
by the first right-click assignment and finally the top end. Clear earlier
main assignments if needed. The Dock can have one trigger. Clear it before
moving it to another edge.

The available positions follow the primary display's logical size. An
inactive saved position stays editable and resumes working when it fits.
Choose **Apply** to save all edits together or **Revert** to discard them.
**Restore defaults** followed by **Apply** returns to the built-in layout
that follows the Dock. Clearing every assignment instead disables all
perimeter triggers. Keyboard shortcuts remain available in either case.

## Settings Transactions

Settings keeps one revisioned snapshot. It fetches the snapshot on connect
and again after every `SettingsChanged` event, so edits made by the CLI, the
Control Center's Dark Mode tile, or another client appear immediately. Edits
are submitted as typed actions carrying the revision they were drafted
against; the compositor validates, persists, applies, and journals each one.
A stale revision or backend failure shows a banner with the compositor's
reason, and the page returns to the authoritative state. Settings edits are
refused while the session is locked.

Instant pages emit an action per change while a control moves; Settings
sends only the newest draft of each kind. If the compositor link drops,
drafts are held and sent after the reconnect.

The wire schema is in [persistent settings](ipc.md#persistent-settings).
Settings, the CLI, and other IPC clients share one authority, one revision
counter, and one mutation journal.

## Permission

An anonymous IPC connection holds no observation or command capability
(fail-closed, [ADR-0304](../adr/0304-fail-closed-authorization-reaches-every-first-party-client.md)).
Every Settings connection claims the built-in `tessera-settings` scope, which the compositor
grants to `/usr/bin/tessera-settings`, `/usr/local/bin/tessera-settings`, and
— in a debug build — the `tessera-settings` binary beside the running
`tessera` executable (see `[ipc.scope_executables]` in the
[Configuration Reference](config.md)). The scope observes settings, windows,
outputs and system status, permits settings transactions, and focuses only a
window Settings owns, so a later invocation can raise the running window.
When the compositor grants the scope but withholds the `session` capability,
Settings opens **read-only**: it shows live settings, labels itself
read-only, and refuses each edit with the reason. A copy of Settings whose
scope claim is refused has nothing it may observe and reports the refusal.

## Live Controls

| Surface | Access | Scope |
|---------|--------|-------|
| Control Center | `Super+S`, left-click the shared edge or use IPC | Wi-Fi, Bluetooth, Cast, Do Not Disturb, color scheme, volume, brightness, microphone, keyboard backlight, Stay Awake, battery, media, tray |
| Notifications | `Super+N` or right-click the shared edge or top-right corner | Read and dismiss messages |

Live controls change service state, not persistent configuration. Their wire
schema is in [live system controls](ipc.md#live-system-controls).

[ADR-0238](../adr/0238-settings-is-a-standalone-application-behind-its-own-scope.md)
records the move to a standalone application and the Settings scope;
[ADR-0239](../adr/0239-the-control-center-is-a-right-anchored-sheet.md)
records the Control Center sheet. [ADR-0308](../adr/0308-adaptive-hot-zones-and-notification-placement.md) describes shared edge bindings.
