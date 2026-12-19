# How to Manage Borderless Windows

Move and resize windows without adding a compositor title bar. These gestures
work with undecorated clients such as `foot` and with applications that draw
their own decorations.

## Move a Window

1. Move the pointer anywhere inside the window content.
2. Hold `Super` before pressing a pointer button.
3. Press and hold the left pointer button.
4. Drag the window to its new position, then release the button.

Moving a tiled, maximized, or fullscreen window changes it to a floating
window before the drag begins. The compositor owns the gesture, so the client
does not need to implement a title-bar drag region.

## Resize from Anywhere

1. Move the pointer inside the window near the edge or corner to resize.
2. Hold `Super`.
3. Press and hold the right pointer button.
4. Drag until the window reaches the required size, then release the button.

The starting pointer position selects the nearest edge or corner. Start near
a corner to resize two axes together. Start near the middle of an edge to
resize one axis.

Tiled, maximized, and fullscreen windows change to floating windows before a
`Super` + right-drag resize begins.

## Resize from an Invisible Border

1. Use a floating window that is neither maximized nor fullscreen.
2. Move the pointer within eight logical pixels outside an edge. Near a
   corner, the corner target extends 24 logical pixels along both adjacent
   edges.
3. Wait for the resize cursor to identify the active edge or corner.
4. Left-drag the border, then release the button at the required size.

Use `Super` + right-drag instead when a window is tiled, maximized, or
fullscreen. Layout-owned windows do not expose the invisible border.

## Move or Resize foot

1. Start `foot` normally. No foot-specific title-bar or resize configuration
   is required.
2. Use `Super` + left-drag anywhere in the terminal content to move it.
3. Use `Super` + right-drag anywhere in the terminal content to resize it.
4. After it is floating, use its eight-logical-pixel outer border for direct
   resize when convenient.

The same procedure applies to any Wayland `xdg_toplevel`, regardless of
whether the client provides decorations.

## Show Client-Side Title Bars

Set the decoration policy when an application-drawn title bar is preferred:

```toml
[ui]
window_decorations = "client-side"
```

Save the configuration. Existing decoration-aware Wayland windows reconfigure
without restarting. Restore the default borderless policy with
`window_decorations = "borderless"`.

## Minimize, Restore, or Close a Window

Right-click the application's Dock icon or launcher cell and choose the
required window action. Follow [How to Use the Dock and
Pivot](dock-and-launcher.md#use-the-application-menu) for multi-window and
restore behavior.

## Choose the Minimize Animation

1. Run `tessera-settings dock`, or open Settings from the Control Center's
   ⚙ button and select **Dock**.
2. Set `Minimize animation` to `Genie`, `Scale`, or `Suck`.

The change applies immediately and persists as `minimize_animation` in the
`[dock]` table. Windows fly into their Dock tile with the selected effect;
restoring a window plays the flight in reverse out of the same tile. See
the [configuration reference](../reference/config.md#dock) for the key.

## Fullscreen a Window

1. Focus the window to fill the screen with.
2. Press `Super+F11`. Press it again to return to the previous window size
   and position.

This works for any focused window, including one that never asks for
fullscreen itself — a game that only ships a windowed mode, for example.
The window is configured to cover the whole output, the Dock and the wallpaper
animation stand down, and the floating geometry from before the fullscreen entry
is restored on exit. A window the application itself put
fullscreen (its own in-app `F11` or menu item) leaves through the same
`Super+F11` binding.

Bare `F11` stays unbound, so an application's in-app fullscreen shortcut
keeps working unchanged. The binding is rebindable with the `fullscreen`
action in `[[keybind]]`; see the
[Configuration Reference](../reference/config.md#key-bindings). To fullscreen
another window without focusing it first, use the command line:

```console
tessera window fullscreen 42 on
tessera window fullscreen 42 off
```

## Keep a Window on Top

1. Focus the window to keep above the others.
2. Right-click the application's Dock icon and open the `Options ▸` submenu.
3. Toggle `Always on Top` (a checkmark indicates it is enabled).

An always-on-top window stacks above every normal window and stays there
when other windows are raised, but remains below compositor chrome such as
the Dock. The flag is compositor-internal and session-scoped: it is not
written to the configuration and clears when the session ends. The Dock row
is unavailable for minimized and fullscreen windows.

## Where a New Window Opens

A new window opens at its window-rule position, its remembered position from
a previous session, or — failing both — a staggered diagonal position. When
the resolved position is already exactly occupied by a live window (a second
window of the same application most commonly), the new window steps
diagonally down-right in 32-pixel increments until it finds a free spot, so
both title areas stay visible instead of the new window hiding the old one.

The stagger lasts only for the current session. It is not written to the
remembered-position store: close the window where it opened and the next
session opens it at the original position again. Move or resize the window
and the position you chose is what gets remembered.

## Which New Windows Get Focus

A newly opened window takes focus and comes to the front when it is the
first window of an application that was not running (any launch: the Dock,
the launcher, a terminal, D-Bus activation, or a portal), when it is a
dialog of a live parent window (including permission prompts from the
portal, which belong to the app that asked), when the launch was directed
to a specific workspace, when its workspace was empty, or when the
application presented an activation token.

Additional windows an already-running background application opens on their
own do not steal your keyboard focus — they appear without taking focus,
and you can reach them from the switcher, Vista, or the Dock. They
are never buried below existing windows; they simply wait for you.

## Pick a Window in Vista

Press `Super+O` (or run `tessera vista`) to open Vista: every
window on the current workspace appears as a live thumbnail, with a
workspace rail on the left. Click a thumbnail to focus that window and
close Vista; click a rail tile to switch workspaces while the
overview stays open. `Escape`, `Super+O` again, or a click on empty space
dismisses it.

## Switch Windows with Live Previews

1. Hold `Super`.
2. Press `Tab` to select the next window, or `Shift+Tab` to select the
   previous window.
3. Keep holding `Super` while pressing `Tab` again to move through the live
   preview strip.
4. Release `Super` on the required window.

The highlighted window is selected in the live preview strip and receives
focus when `Super` is released and the strip closes.

## Control a Window from the Command Line

Query the current ids, then issue a control command:

```bash
tessera window
tessera window focus 42
tessera window minimize 42
tessera window always-on-top 42 on
tessera window fullscreen 42 on
tessera window close 42
```

See the [Command-Line Reference](../reference/cli.md) for the complete command
table.
