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
| `cast` *(optional, `--features miracast`)* | Hardware | Explicit Apply, effective on reconnect | [Wireless display video preferences](config.md#cast) and negotiated receiver modes ([ADR-0338](../adr/0338-optional-miracast-module.md)) |
| `input` | Hardware | Instant | Tessera input policy and libinput backend (keyboard repeat, mouse and touchpad) |
| `power` | System | Explicit Apply button | Named profiles for dimming, locking, display power and sleep on each power source |
| `appearance` | Personalization | Preview locally, then Apply | [Color themes](config.md#color-themes), accent, scheme, contrast, desktop preferences and portal projection |
| `wallpaper` | Personalization | Live WYSIWYG preview, then Apply | Image, video, 3D model (with optional background), layered parallax editor, file chooser, and battery pause policy |
| `sound` | Personalization | Instant, gain commits on release | [System sound effects](config.md#system-sounds), theme, independent gain and five event categories |
| `dock` | Personalization | Instant | Tessera `[dock]` configuration |
| `hot-zones` | Personalization | Explicit Apply button | Tessera [hot zone bindings](config.md#hot-zones) |
| `accessibility` | Personalization | Instant | Tessera accessibility preferences |
| `users` | System | Current user only | Local accounts and Tessera portrait |
| `privacy` | System | Instant (local portal) | Persisted ScreenCast permissions (`org.atrium.Portal.ScreenCastPermissions`) |
| `about` | System | Read-only | Local device, processor, memory, operating system and kernel |

The `about` page reads local device information and remains available while
Settings reconnects. Click the device to replay the animation. To rotate
it, drag horizontally, scroll sideways with two fingers, or hold Shift and
use the mouse wheel. Vertical scrolling moves the page.
The picture is a family illustration. Memory shows the kernel's
reported total in GiB, which can differ from installed RAM.

Search matches each page's title, id and keywords.

## Local users and portraits

Open **Settings → User Accounts** to see the current user and other local
interactive users. Settings uses the login UID range in `/etc/login.defs`.
Other accounts are read-only.

Use **Choose photo** to crop a local image to a square. If the chooser
fails, enter an absolute path and select **Use photo**.

Click the current portrait or **Edit 3D avatar** to open the editor.

- **Framing** offers head, half-body and full-body views. Drag to pan,
  right-drag to orbit and use the wheel to zoom. A touchpad can pan with two
  fingers and zoom with a pinch when the compositor exposes pointer gestures.
  Double-click the preview to reset the camera.
- **Motion bindings** previews clips and assigns an idle loop, a centered
  lock-screen action and a Control Center action. Automatic idle shuffles
  idle clips. The lock screen prefers `greeting` and otherwise picks a random
  action. Control Center picks a random action. Each role can also be off.
- **Model** chooses an installed or saved model, imports a VRM, and adds
  idle or one-shot VRMA clips. File stems identify clips and must be unique.
  A failed portal request exposes a local path field for the next import.

**Save and use** stores the model, motions and camera in the current user's
data directory. The default data home is `~/.local/share`. Cancel, Escape,
switching models and leaving the page discard the current draft. **Automatic
portrait** resumes normal photo and model discovery. Original files remain
intact. The development preview keeps changes in memory.

## Wallpaper

Open **Settings → Wallpaper** or run `tessera-settings wallpaper`.
The 16:9 preview canvas renders the active draft live using the same wallpaper
engine as the compositor — including animated images, video playback, 3D models,
and interactive pointer-driven parallax depth as you move the cursor over the
preview. Choose **Apply** to persist and activate the wallpaper, or **Revert**
to discard draft edits. **Pause animated wallpaper on battery** suspends
animated decoding and motion on battery or in Power Saver mode; fullscreen
occlusion and the lock screen always suspend playback automatically.

## Dock

Select a minimize style to apply it and watch a window minimize and return.
Click the picture to replay without changing settings. Reduced motion keeps
the preview still. Both Dock and Hot Zones use the static wallpaper when
available, with the built-in picture as a fallback for dynamic backgrounds.

## Hot Zones

Open **Settings → Hot Zones** or run `tessera-settings hot-zones`.
The interactive mini-desktop Overview follows the primary display's proportions
and shows every active binding directly on the perimeter. Drag any edge marker
along an edge or into a corner, fine-tune an edge offset with the `0%–100%`
position slider, or click a marker to edit its **Main action** and optional
**Right-click action** (for click triggers). Set **Main action** to
**Unassigned** to let clicks pass through and disable hover at that spot. Hover
bindings perform one action after a dwell. Selecting a marker previews its
trigger directly in the Overview canvas.

The default top-edge end (`at = 0.85`) and top-right bindings open Control
Center on left-click and Notifications on right-click. To move Notifications
and its popups together, assign Notifications as the main action at the
desired position. The first main assignment determines placement, followed
by the first right-click assignment and finally the top end. Clear earlier
main assignments if needed. The Dock can have one trigger. Clear it before
moving it to another edge.

Edge bindings use continuous normalized offsets (`0.0..=1.0`) and shrink
symmetrically to fit narrow displays rather than going dormant. Choose
**Apply** to save all edits together or **Revert** to discard them.
**Restore defaults** followed by **Apply** returns to the built-in layout
that follows the Dock. Clearing every assignment instead disables all
perimeter triggers. Keyboard shortcuts remain available in either case.

## Privacy

Open **Settings → Privacy** or run `tessera-settings privacy` to audit and
revoke persisted ScreenCast permissions granted through
`xdg-desktop-portal-atrium` ([ADR-0328](../adr/0328-tiered-screencast-persistence-and-revocation.md)).
Each row shows the application identifier, target label, and whether any capture
session is currently live. **Revoke** deletes a single grant and immediately
terminates any active ScreenCast session backed by it; **Revoke all** clears
every persisted grant and closes all corresponding live sessions. Raw restore
tokens are never exposed by the portal management interface.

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
the trusted sibling `tessera-settings` binary beside the running `tessera`
executable (see `[ipc.scope_executables]` in the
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
| Control Center | `Super+S`, left-click the shared edge or use IPC | Wi-Fi, Bluetooth, Cast *(when available/active)*, Do Not Disturb, color scheme, volume, brightness, microphone, keyboard backlight, Power profile, battery, media, tray |
| Notifications | `Super+N` or right-click the shared top-edge slot | Read and dismiss messages |

Live controls change service state, not persistent configuration. Their wire
schema is in [live system controls](ipc.md#live-system-controls).

[ADR-0238](../adr/0238-settings-is-a-standalone-application-behind-its-own-scope.md)
records the move to a standalone application and the Settings scope;
[ADR-0239](../adr/0239-the-control-center-is-a-right-anchored-sheet.md)
records the Control Center sheet; [ADR-0326](../adr/0326-flexible-hot-zone-placement-and-overview-preview.md)
describes flexible perimeter hot-zone placement and Overview previews;
[ADR-0328](../adr/0328-tiered-screencast-persistence-and-revocation.md)
describes ScreenCast permission auditing and revocation.
