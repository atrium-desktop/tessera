# tessera-settings

Tessera Settings: the standalone application that edits the compositor's
persistent settings ([ADR-0238](../../docs/adr/0238-settings-is-a-standalone-application-behind-its-own-scope.md)).

```bash
tessera-settings            # open Settings
tessera-settings display    # open Settings on the Display page
tessera-settings sound      # edit desktop sound effects
```

A running window receives the page and raises itself instead of a second
window opening.

## Layout

- **Library** (`src/lib.rs`): everything that needs no display server.
  - `module` — the `SettingsModule` contract and `ModuleRegistry`: stable ids
    (also the deep-link segment), localized titles and summaries, icons and
    identity tints, categories, search keywords, apply policy,
    and — for explicit-apply modules — the draft state, apply,
    and revert the window's apply bar drives.
  - `kit` — the design kit every page is built from
    ([ADR-0295](../../docs/adr/0295-settings-design-kit-and-host-owned-apply-bar.md)):
    grouped cards of rows (switch, menu, segmented, slider, field, value,
    note), callouts, and empty states, laid out from the Settings tokens in
    `tessera-design` (`SettingsColors`, `SettingsMetrics`, the product type
    scale). Pages never choose colors or sizes themselves. Switches, sliders,
    and fields are named after their row for assistive technology (menus and
    segments are named by their value and labels, read after the row title),
    text-holding geometry grows
    with the accessibility text scale, and a row whose control would crowd
    its title stacks the control beneath it.
  - `catalog` registers twelve default pages (plus the optional `miracast`-gated
    Cast page per [ADR-0338](../../docs/adr/0338-optional-miracast-module.md)).
    Display, Input, Power, Appearance, Wallpaper, Sound, Dock, Hot Zones,
    Accessibility and Privacy use compositor or local portal snapshots.
    User Accounts and About stay available offline.
  - `host.rs` owns the registry, selection, search, connection state and
    settings outbox. The outbox keeps the newest draft per action kind while
    disconnected.
  - `host/navigation.rs` builds the sidebar and compact page picker. Module
    metadata is fixed at registration. Locale and query changes refresh the
    localized titles and search groups.
  - `host/layout.rs` composes the window, page header, connection notices,
    selected module and explicit apply bar.
- **Binary** (`src/main.rs`, `src/app/`)
  - `app/mod.rs` starts the Wayland client and coordinates the event loop.
    Edits leave the outbox before poll.
  - `app/window.rs` handles shell events. One dispatch batch applies the last
    acknowledged size and latest monitor scale together.
  - `app/frame.rs` schedules presentation and advances the caret clock. All
    pages coalesce motion and scrolling while waiting for the Wayland frame
    callback. Button and key events can trigger an immediate frame.
  - `app/gpu.rs` — builds the Optics UI before acquiring a swapchain image.
    Unchanged pointer and caret updates skip presentation. The device canvas
    requests its own repaints for gestures and animation.
  - `app/accounts.rs` reads local account names once. `app/panels/` renders
    the primary-display diagram, Dock animation and portrait. Worker threads
    handle the file chooser, wallpaper decoding and offscreen VRM thumbnails.
    The preview executable suppresses portrait writes.
  - `editor.rs` presents the 3D portrait controls. The editor session in
    `app/panels/studio.rs` keeps the model and device on a worker, sends
    one preview request at a time, and stops requesting frames while the
    preview is outside the viewport. Profile storage belongs to
    `tessera-avatar`.
  - `app/seat.rs` handles Wayland pointer events, keyboard shortcuts and cursor
    shapes. `app/input.rs` translates coordinates and accumulates input until
    the next build.
  - `app/selection.rs` and `app/clipboard.rs` handle the Wayland clipboard for text
    fields (`Ctrl+C`, `Ctrl+X`, `Ctrl+V`).
  - `app/link.rs` — the compositor link (below).
  - `app/instance.rs` — the per-session single-instance socket.

## Boundaries

Settings reaches the compositor only over `$XDG_RUNTIME_DIR/tessera.sock`;
it has no Rust dependency on the compositor. Modules own presentation and
local drafts and never read configuration, probe hardware, or touch a
transport.

The link keeps two connections. The **command** connection claims the
built-in `tessera-settings` scope, fetches snapshots, commits typed
`SettingsAction`s with the observed revision, and renews its lease. The
**watch** connection subscribes to events and turns every `SettingsChanged`
into a refresh, so edits made elsewhere reach the open window. Both reconnect
with bounded backoff.

The compositor grants the scope to `/usr/bin/tessera-settings`,
`/usr/local/bin/tessera-settings`, and the trusted sibling `tessera-settings`
binary beside the running compositor;
`[ipc.scope_executables]` replaces that list. The scope permits settings
transactions and focuses only a Settings-owned window, which is how a second
invocation raises the running one. A build the compositor refuses opens
**read-only**: it shows live settings and refuses edits visibly.

## Keyboard

| Key | Action |
|-----|--------|
| `Ctrl+F` | Focus the search field |
| `Enter` (in search) | Open the first result |
| `Escape` | Clear the search, or close an open menu |
| `Up`, `Down`, `Return`, `Space` | Move through and choose from an open menu |
| `Ctrl+C`, `Ctrl+X` | Copy or cut the selected text |
| `Ctrl+V` | Paste text from the Wayland clipboard |
| `Ctrl+W`, `Ctrl+Q` | Close the window |

## Development & Testing

Follow the four-layer workflow ([ADR-0257](../../docs/adr/0257-explicit-ipc-socket-override-and-settings-preview-harness.md)):

```bash
# Layer 1: unit & wire-level mock tests (no display server)
cargo nextest run --locked -p tessera-settings

# Layer 2: standalone preview window with wire-level mock IPC (no compositor)
cargo run --locked -p tessera-settings --example settings-preview -- \
  --preset multi-display display

# Layer 3: run the nested session in one terminal
./scripts/run-nested-session.sh --profile release-fast

# In a second terminal, open Settings against that session
bin=$(./scripts/run-nested-session.sh --profile release-fast --print-bin-dir)
TESSERA_IPC_SOCKET="$(./scripts/run-nested-session.sh --profile release-fast --print-ipc)" \
  "$bin/tessera-settings"
```

## Measuring responsiveness

Run the same preset, build profile, font configuration and machine for
comparisons. Repeat the run to check for scheduling noise.

```sh
cargo run --locked -p tessera-settings --example settings-preview -- --benchmark --preset multi-display
TESSERA_SETTINGS_TRACE_FRAMES=1 cargo run --locked -p tessera-settings --example settings-preview -- --device MateBook
```

The headless benchmark warms up for 40 frames and measures 240 builds per
scenario. It reports median and p95 CPU times in microseconds for building
and laying out the UI, then for capturing and activating changed snapshots.
Motion crosses a static header. Scrolling reverses direction and can reach a
page boundary. Navigation cycles through four modules. Resizing crosses the
compact breakpoint. Snapshot percentiles exclude skipped frames. The run
uses mock data and needs neither Wayland nor a GPU.

The optional window trace writes timings to stderr. `queue_us` starts at
the first input handled for the build and includes waits for frame callbacks.
A value of `-1` means no seat input. `total_us` starts after that wait.
Compare `build_us`, `acquire_us`, `record_us`, `submit_us` and `present_us`
for frames with `presented=true`. Surface creation and resizing have separate
`configure_us` records. Acquire includes CPU time waiting for a swapchain
image. GPU execution and physical display latency require separate profiling.
Tracing adds logging overhead and is disabled by default.

## Related Documentation

- [Settings Reference](../../docs/reference/settings.md)
- [First-Party Application Development](../../docs/dev/first-party-applications.md)
- [IPC Reference: persistent settings](../../docs/reference/ipc.md#persistent-settings)

## About this device

Open the installed page with `tessera-settings about`. Clicking the portrait
replays the animation. Rotate it by dragging horizontally with the left mouse
button, swiping horizontally with two fingers on a touchpad, or holding Shift
while scrolling the wheel. Vertical scrolling moves the page. Reduced motion skips
the opening animation and restores the resting angle immediately on release.

The production app reads Linux DMI or device tree data, procfs and os-release
once on startup. It requests no serial number or UUID. RAM is the kernel's
`MemTotal` in GiB. The page works without a compositor settings snapshot.
The model caption comes from firmware. A portrait represents a family or a
shared form factor. An unknown series falls back to a chassis illustration,
then a neutral monitor when the chassis is also unknown.

### Preview and verification

Run these commands at the repository root.

```sh
cargo run -p tessera-settings --example settings-preview -- about
cargo run -p tessera-settings --example settings-preview -- --list-devices
cargo run -p tessera-settings --example settings-preview -- --device MateBook --size 420x360
cargo run -p tessera-settings --example settings-preview -- --device MacStudio --mode disconnected
cargo run -p tessera-settings --example settings-preview -- --device Unknown
```

The preview uses the current computer even with a mock settings preset.
`--device` bypasses hardware probing and opens About with the selected
illustration ID. It leaves system details unavailable. The production binary
does not accept this option.

Regenerate the [notebooks](../../docs/dev/design/device/notebooks.png),
[covers](../../docs/dev/design/device/covers.png),
[towers](../../docs/dev/design/device/towers.png),
[compact PCs](../../docs/dev/design/device/compact.png) and
[all-in-ones](../../docs/dev/design/device/all-in-one.png) with the Optics
CPU canvas. This needs a font with Chinese glyphs for the captions.

```sh
cargo run -p tessera-settings --example device-gallery -- docs/dev/design/device
cargo test -p tessera-settings -p tessera-design -p tessera-i18n --all-targets
```

Add model aliases in `src/app/device/classify.rs` and exercise ambiguous
names across chassis types in `src/app/device.rs`. New artwork belongs in
`tessera-design/src/device.rs`. Add a caption to `examples/device-gallery.rs`
for each new family. The geometry and scaled canvas tests iterate the full
catalog automatically.
