# How to Use the Dock and Pivot

Start applications, switch between their windows, and use app-level window
actions from the compositor chrome.

## Identify a Dock Application

1. Move the pointer over an application icon in the Dock.
2. Read the application name in the callout bubble pointing at the icon.

The name callout follows the icon while the Dock magnification settles for both
closed and running applications. Moving to a different icon updates the label,
and leaving the Dock hides it. Pivot displays application names below their icons.

## Reveal a Hidden Dock

When a maximized or overlapping window covers the Dock's edge, the Dock hides
automatically and leaves nothing on screen. Its edge Hot Zone brings it back:

1. Move the pointer toward the middle of the Dock's screen edge. A thin tab
   flush with the edge fades in as you approach.
2. Rest the pointer against the edge for about 140 milliseconds. The Dock
   slides in. A quick sweep along the edge does not reveal it.
3. Move onto the Dock and use the required application tile.
4. To dismiss, move the cursor away (the Dock hides after a brief delay),
   click anywhere outside the Dock, or press `Escape`.

Moving the pointer back off the edge during the reveal cancels it. Only a
narrow strip against the screen edge triggers, so a window's own buttons near
that edge stay clickable.

A fullscreen window silences every Hot Zone, so the Dock cannot be summoned
until fullscreen ends. Minimized windows do not affect either policy.

The edge, the approach distance, and the dwell are configurable. See
[Hot Zones](../reference/config.md#hot-zones) in the Configuration Reference.

## Check Status at a Glance

The Dock holds only applications. Click the Glance HUD's Hot Zone (the middle
of the top edge by default) to see the time, your workspace, the battery and
the readings that need attention. See [How to Read Status and Use the Control
Center](hud-and-control-center.md#glance-at-status).

## Open the Launcher

Press `Super+Space` or click the Applications tile in the Dock. Use
`Tab` and `Shift+Tab` to switch categories. Use the arrow keys to move
through the grid and `Enter` to activate an application.

## Search with Pivot

Type part of a name, description, desktop ID or keyword. Use `Up` and
`Down` to select a result and `Enter` to activate it. Prefix a query
with `@` for windows, `>` for system commands or `=` for arithmetic.
Pressing `Enter` on a calculation copies the result.

Click in the search text or use `Left`, `Right`, `Home` and `End` to move
the caret. Drag or hold `Shift` while moving to select text. `Ctrl+A`
selects all and `Ctrl+U` clears the field. While composing with an input
method, Pivot displays the preedit and waits for committed text before
updating results.

`Escape` clears a query, then closes the panel when the field is empty.
You can also press `Super+Space` again or click outside the panel.

### Preview and Debug Routing

For development, visual inspection, and verification without input gestures or keybindings:

```bash
TESSERA_PREVIEW=pivot cargo run -p tessera
```

This runs a fully mocked, zero-side-effect component sandbox that boots directly into the Pivot search surface on startup and isolates state in a disposable temporary directory.

## Start or Focus an Application

1. Select an application in the Dock or Pivot.
2. If the application has a running window, wait for tessera to focus and raise
   that window.
3. If the application is not running, wait for tessera to start it.

Use the application menu when an application has several windows and you
need to choose one explicitly.

## Pin or Unpin a Dock Application

The Dock splits into two sections: pinned applications on the left, and
applications that are running but not pinned on the right of a divider. Both
sections show one tile per application, however many windows it has. A
transient tile disappears again when its last window closes.

An unconfigured Dock contains only the leading `Applications` tile. Start an
application from the launcher to make its transient tile available for
pinning.

Use the application menu:

1. Right-click a Dock tile.
2. Hover `Options` and select `Keep in Dock` to toggle whether the application
   stays pinned in the Dock.

Or drag the tile:

1. Press a tile and drag it. Neighbouring tiles shift aside to preview the
   landing slot.
2. Drop a transient tile inside the pinned strip to pin it at that position.
3. Drag a pinned tile away from the Dock until it turns translucent and the
   `Remove` callout appears above it (or drop it past the divider), then
   release to remove it from the Dock. If it is still running, it stays in the
   transient section.

Both paths write the change back to the `[dock] pinned` list in the
[Configuration Reference](../reference/config.md#dock). To opt into automatic
selection, empty the list and set `autopopulate = true`.

## Use the Application Menu

1. Right-click an application icon in the Dock.
2. Select a window title (marked with a window icon and a checkmark on the
   active window) to focus or restore that window.
3. Select `Open` or `New Window` to start another instance.
4. Hover `Options` to open the submenu:
   - Toggle `Keep in Dock` (checked when pinned).
   - For a single visible non-fullscreen window, toggle `Maximize Window` /
     `Restore Window` or `Always on Top` (checked when pinned on top).
5. Select `Show All Windows` to open the Overview.
6. Select `Hide` (or `Show` when all windows are minimized) to minimize or
   restore the application's windows.
7. Select `Quit` to request a graceful close of the application's windows.

An always-on-top window stays above normal windows but below compositor chrome
such as the Dock. The flag lasts until you clear it or the session ends. Press
`Super+Shift+T` to toggle it for the focused window.

The menu opens as a callout anchored to the owning application icon with its
pointer aligned to the icon centre, freezing Dock magnification while open.
Use `Up`/`Down`/`Left`/`Right`/`Enter` to navigate by keyboard, or press
`Escape` / click outside the menu to dismiss it.

## Manage a Borderless Application Window

Use compositor gestures when an application does not provide its own title
bar or resize frame. Follow [How to Manage Borderless
Windows](window-management.md) for the move and resize procedures.
