# Configuration Reference

Exact reference for the tessera configuration file at
`$XDG_CONFIG_HOME/tessera/config.toml` (defaulting to `~/.config/tessera/config.toml`).
For the design behind it, the loader, and the live-reload contract, see
[ADR-0026](../adr/0026-configuration-system.md).

The file is TOML. It is hot-reloaded: save it and behavior changes without a
restart. A malformed file or an unknown field is reported as a `config:`
log diagnostic and never crashes the compositor.

## Programmatic Edits

The Settings application (`tessera-settings`) does not write TOML directly.
It submits revisioned, typed settings transactions to the compositor, which validates authority, serializes
all configuration writes, and applies live state. Dock pin changes use the
same serialized path.

`tessera-config::ConfigStore` translates the accepted dock, hot zone, input, output,
desktop-preference, and idle-policy edits into TOML. Each edit preserves
comments and unrelated keys, validates the complete resulting schema, flushes
a temporary file in the same directory, and atomically replaces the
configuration file. A malformed or schema-incompatible existing file is left
untouched.

## Top-Level Fields

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `schema_version` | integer | required | Schema major version. Must be `2`. A different value is rejected with a diagnostic; supported migrations are explicit through `tessera config migrate`. |
| `[[keybind]]` | array of tables | built-in defaults | Global key bindings. See [Key Bindings](#key-bindings) and [System Shortcuts](keyboard-shortcuts.md). |
| `[[window_rule]]` | array of tables | none | Placement rules applied to newly-mapped toplevels. See [Window Rules](#window-rules). |
| `[display]` | table | `topology = "mirror"` | Default extend-or-mirror policy for connectors without an explicit role. See [Displays](#displays). |
| `[layout]` | table | gaps `8`, master_ratio `0.5` | Tiling policy parameters. See [Layout](#layout). |
| `[dock]` | table | automatic pins | Applications pinned to the dock. See [Dock](#dock). |
| `[hot_zones]` | table | Dock, Skylight, Overview, Control Center and Notifications zones, 48 px proximity; 140 ms dwell | Screen-edge and corner triggers that summon chrome surfaces. See [Hot Zones](#hot-zones). |
| `[ui]` | table | `hicolor` icons, `default` 24 px cursor, borderless windows, full motion | Desktop-wide UI and window-presentation policy. See [UI](#ui). |
| `[input.keyboard]`, `[input.mouse]`, `[input.touchpad]`, `[[input.mapping]]` | tables | repeat 25/250 ms, neutral mouse, natural touchpad, no bindings | Keyboard repeat, mouse/touchpad motion, and absolute-device output bindings. See [Input](#input). |
| `[input_method]` | table | `enabled = true`, `command = []` | Supervised Wayland input-method daemon (`zwp_input_method_manager_v2` / `zwp_virtual_keyboard_manager_v1`; [ADR-0307](../adr/0307-supervised-wayland-input-method-capability-handoff.md)). See [Input Method](#input-method). |
| `[wallpaper]` | table | built-in image | Image, video, 3D, or multi-plane parallax wallpaper. See [Wallpaper](#wallpaper). |
| `[lock_screen]` | table | cinematic layout, built-in lock artwork | Lock-screen composition and independently selected background. See [Lock Screen](#lock-screen). |
| `[idle]` | table | recommended, no idle suspend | Ordered inactivity, session-lock, display-power, and suspend policy. See [Idle and Locking](#idle-and-locking). |
| `[sounds]` | table | 50% gain | [System sounds](#system-sounds) |
| `[battery]` | table | warn at 20% and 5% | Low-battery warning thresholds. See [Battery](#battery). |
| `[night_light]` | table | disabled, 3400 K, 21:00–07:00 | Scheduled or manual warm color-temperature shift. See [Night Light](#night-light). |
| `[cast]` | table | validated 720p30 formats, desktop source, source opening, audio off, 30 fps, ports 7236/19000 | Out-of-process Miracast service: formats, source, pacing, ports, audio, and timeouts. See [Cast](#cast). |
| `[network]` | table | `backend = "auto"` | Station-network service backend: prefer Kestrel, then NetworkManager when running. See [Network](#network). |
| `[[output]]` | array of tables | none | Per-connector display policy: extend or mirror, source, mode, scale, position, transform, primary. See [Outputs](#outputs). |
| `[[gesture]]` | array of tables | built-in three/four-finger defaults | Touchpad gesture bindings. See [Touchpad Gestures](#touchpad-gestures). |
| `[accessibility]` | table | no zoom, no inversion, no high contrast, no sticky/slow/bounce keys, accessibility bus off | Visual, keyboard, and screen-reader assistance. See [Accessibility](#accessibility). |
| `[screenshot]` | table | XDG Pictures directory, cursor included | Screenshot output policy. See [Screenshots](#screenshots). |
| `[compositor]` | table | realtime on, frame pinned, rt 10, nice −10, watchdog 100 ms | Frame-loop scheduling protection: realtime priority, CPU pinning, mlock, stall watchdog. See [Compositor Scheduling](#compositor-scheduling). |
| `[appearance]` | table | system color scheme, normal contrast, opaque material, standard fonts and scale | Desktop-wide color, contrast, chrome material, and typography preferences. See [Appearance](#appearance). |
| `[agent]` | table | lockdown on | Agent authorization policy: whether unpaired connections keep privileged capabilities. See [Agent Authorization](#agent-authorization). |
| `[audit]` | table | `capacity = 4096` | In-memory FIFO ring buffer backing the unified observability event bus. See [Audit (Observability Event Bus)](#audit-observability-event-bus). |
| `[ipc]` | table | built-in scope policies | Optional named IPC scopes and capability limits. See [IPC](#ipc). |
| `[interaction_domain_sandbox]` | table | default deny | Process-resource budgets for new Interaction Domain application launches; network and host files remain isolated. See [Interaction Domain Sandbox](#interaction-domain-sandbox). |

## Environment

Wallpaper and desktop-preference environment overrides are selected at
process startup. Configuration remains the persistent source; overrides are
not written back to TOML.

| Variable | Default | Description |
|----------|---------|-------------|
| `TESSERA_ICON_THEME` | `[ui] icon_theme`, then `hicolor` | Highest-precedence icon theme override used by the Dock, launcher, and exported toolkit preference. No GNOME or KDE settings database is consulted. |
| `XCURSOR_THEME` | `[ui] cursor_theme`, then `default` | Highest-precedence cursor-theme override used by compositor rendering and exported toolkit preferences. |
| `XCURSOR_SIZE` | `[ui] cursor_size`, then `24` | Highest-precedence cursor size override. Values outside 8–128 are ignored. |
| `TESSERA_WALLPAPER` | `[wallpaper]`, then bundled image | Process-start source override. Accepts an image, animated image, short video, or model-only `.glb` and disables the configured source mode for that process. |
| `TESSERA_WALLPAPER_MODEL` | configured model, then unset | Process-start 3D-model override. Set to `builtin` for the procedural knot or to a `.glb` path. Ignored when `TESSERA_WALLPAPER` is a `.glb` or the configured mode is parallax. |
| `TESSERA_BACKEND` | `auto` | Presentation backend target: `auto`, `drm`, `nested`, or `headless`. When `auto`, automatically selects `nested` if `$WAYLAND_DISPLAY` is present, or `drm` on bare-metal virtual terminals. `headless` runs an offscreen virtual output (`VIRTUAL-headless`) with full Vulkan rendering and IPC capture for automated testing and CI. |
| `TESSERA_HEADLESS_OUTPUT` | `1280x720@60@1.0` | Virtual output geometry, refresh rate, and scale (`WxH[@Hz[@scale]]`) when `TESSERA_BACKEND=headless`. |
| `TESSERA_IPC_SOCKET` | `$XDG_RUNTIME_DIR/tessera.sock` | Session IPC socket path. The compositor binds it, and `tessera-shell`, `tessera-idle`, the `tessera` CLI, `tessera-settings`, `tessera-mcp`, and `tessera-nora` connect to it when no `--socket` flag is given. It must be an absolute path: the compositor refuses to start on an empty or relative value, and clients refuse to connect. It selects only the endpoint: scope executable checks and lock-screen refusal still apply. The compositor passes it on to the applications it launches. See [IPC](ipc.md). |
| `TESSERA_PREVIEW` | unset | Direct component preview routing: `pivot`, `control-center` (or `control_center`), `skylight`, `vista`, or `reel` (also accepts `switcher`). Opens directly into the requested surface on startup and isolates state in a temporary disposable sandbox directory. |
| `TESSERA_PRESENTATION_MODE` | `auto` | Unified hardware presentation bypass policy (ADR-0291): `auto` (default, enables Direct Scanout -> Overlay -> Underlay with atomic `TEST_ONLY` proof and fail-closed GPU composition) or `composite` (forces GPU composition on Primary for diagnostics). Replaces the legacy `TESSERA_OVERLAY_OFFLOAD` and `TESSERA_UNDERLAY_OFFLOAD` gates. |
| `TESSERA_COLOR_SCHEME` | `[appearance] color_scheme`, then `system` | Process-start appearance scheme override: `dark`, `light`, or `system`. Overrides persistent configuration for the session and exports to toolkit portals without mutating configuration. Also accepts `TESSERA_THEME` as an alias. |
| `TESSERA_AVATAR_DEBUG_ASSETS` | unset | Set to `1` in debug builds to prepend `crates/tessera-avatar/assets/debug/` to avatar discovery before system stills. Ignored in release builds. |
| `TESSERA_AVATAR_DEBUG_DIR` | unset | Explicit directory override for local debug avatar assets in debug builds. Ignored in release builds. |

The launcher captures image/video, 3D, and client layers into one quarter-scale
RGBA8 offscreen scene and updates a fixed-cost Dual-Kawase backdrop every
frame. Animation is capped at 60 frames per second. Allocation or
unsupported-format failures fall back to the launcher's translucent overlay
for that session.

## Wallpaper

The `[wallpaper]` table selects one explicit rendering mode. It hot-reloads
with the rest of the file. Relative asset paths resolve from the directory
containing `config.toml`; a load failure keeps the previous live scene.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mode` | string | `"image"` | `"image"`, `"video"`, `"3d"`, or `"parallax"`. |
| `source` | string | built-in image | Image path in image mode; required video path in video mode; required `builtin` or `.glb` path in 3D mode; invalid in parallax mode. |
| `background` | string | none | Optional image or video behind a 3D model. Invalid in other modes. |
| `max_shift` | float | `32.0` | Maximum logical-pixel displacement for a parallax layer at depth `1.0`; `1.0`–`256.0`. |
| `transition_ms` | integer | `240` | Approximate 95% parallax settle time after a target change; `80`–`2000` ms. |
| `pause_on_battery` | boolean | `true` | Automatically suspend animated wallpapers (video, 3D, animated GIF/WebP, parallax) while on battery power. Power Saver, fullscreen occlusion, and lock screen always suspend playback. |
| `[[wallpaper.layer]]` | array of tables | none | Two to eight image planes for parallax mode, ordered back-to-front by ascending `depth`. |

Each parallax layer has these fields:

| Field | Type | Description |
|-------|------|-------------|
| `path` | string | Image path. The first plane is normally opaque; later planes normally carry alpha. |
| `depth` | float | Relative distance from `0.0` (fixed/farthest) to `1.0` (nearest/full displacement). |

```toml
[wallpaper]
mode = "parallax"
max_shift = 36.0
transition_ms = 260

[[wallpaper.layer]]
path = "wallpapers/sky.png"
depth = 0.0

[[wallpaper.layer]]
path = "wallpapers/ridge.png"
depth = 0.45

[[wallpaper.layer]]
path = "wallpapers/foreground.png"
depth = 1.0
```

Every plane uses cover scaling with enough overscan for its maximum movement.
Pointer targets update only on exposed wallpaper; the scene interpolates
between samples separated by windows or shell chrome. Setting
`reduced_motion = true` under `[ui]` centers the scene and disables pointer
parallax.
See
[How to Configure the Wallpaper](../how-to/configure-wallpaper.md) for all
four mode examples.

## Lock Screen

The `[lock_screen]` table selects the lock presentation independently from
the desktop `[wallpaper]` table. `tessera-lock` reads it when a new lock client
starts; saving the file changes the next lock screen, not an already secured
one.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `style` | string | `"cinematic"` | `"cinematic"` places the clock at the upper right and a game-style credential rail at the lower right. `"centered"` uses the conventional centered identity column. `"bsod"` renders the nostalgic full-screen stop-screen composition (see below). |
| `[lock_screen.background]` | table | built-in lock artwork | Background source and artwork scrim. It never inherits or mutates `[wallpaper]`. Ignored by `style = "bsod"`, which always paints its own signature blue. |

The background table accepts these fields:

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mode` | string | `"builtin"` | `"builtin"`, `"solid"`, or `"image"`. |
| `source` | string | none | Required static-image path in image mode. Relative paths resolve beside `config.toml`; invalid in other modes. |
| `color` | string | scheme-aware solid | Optional `#RRGGBB` value in solid mode; invalid in other modes. |
| `dim` | float | `0.28` | Dark artwork scrim from `0.0` through `0.85`. Solid backgrounds remain pure and do not receive this scrim. |

```toml
[lock_screen]
style = "cinematic"

[lock_screen.background]
mode = "image"
source = "wallpapers/lock-screen.png"
dim = 0.24
```

Lock images use the shared wallpaper image decoder but retain their own
source and lifecycle. A missing or undecodable custom image logs a warning and
falls back to the bundled lock artwork so presentation failure cannot prevent
locking. The cinematic style is typographic and does not load an avatar; the
centered style's flat initial fallback follows `[appearance]` `color_scheme`
and `accent_color` without a gradient or white overlay. A rejected credential
briefly shakes its rail and holds it red instead of showing an error sentence;
`[ui] reduced_motion = true` disables the shake while retaining the color.
The neutral cinematic rail has no empty password slots, so it does not imply a
fixed or expected password length.

The `bsod` style reproduces the classic stop page as a lock composition: a
flat `#0078D7` field that ignores the background table, a large sad face, a
left-aligned wrapped headline, a cycling `N% complete` counter that reports
real elapsed progress while authentication is genuinely in flight, a
square white credential box that turns red on rejection, and a lower-left
support block whose stop code tracks the authentication phase
(`SESSION_LOCKED`, `CREDENTIAL_MISMATCH`, `AUTH_SERVICE_UNAVAILABLE`). A quiet
corner clock remains during the ambient privacy presentation. It loads no
avatar and honors `[ui] reduced_motion` by freezing the counter.

## Layout

The `[layout]` table stores layout preferences and master-stack tiling
parameters (ADR-0024). Applied live on reload. Note that the current runtime
keeps windows floating (`LayoutRole::Floating`); `default_tiled`, `gaps`, and
`master_ratio` are validated and persisted for the `tessera-desktop::layout`
model rather than driving an active tiling sweep.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `gaps` | integer | `8` | Gap in logical pixels between tiles and around the work-area edge. |
| `master_ratio` | float | `0.5` | Fraction of the work-area width (0.0–1.0) for the master column. |
| `default_tiled` | boolean | `false` | Whether newly created workspaces start in tiled mode. |
| `remember_window_positions` | boolean | `true` | Whether window positions, sizes, and workspaces are persisted across restarts. Window rules can override for specific apps. |

```toml
[layout]
gaps = 16
master_ratio = 0.6
default_tiled = true
```

The work area is the focused output's logical rectangle minus reserved shell
chrome, including the dock. Negative gaps and master ratios outside
`0.0`–`1.0` reject the configuration.

Window rules (`role`) and transient dialogs override `default_tiled` for the
windows they cover.

## UI

The `[ui]` table holds desktop-wide UI and window-presentation policy
([ADR-0029](../adr/0029-animation-and-effect-policy.md) and
[ADR-0063](../adr/0063-compositor-owned-borderless-decoration-policy.md)).
Applied live on reload.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `reduced_motion` | boolean | `false` | Accessibility reduced-motion switch. When `true`, every chrome and UI transition (dock magnification, launcher reveal, fades, slides) resolves to its end state in at most one frame. |
| `icon_theme` | string | `"hicolor"` | Freedesktop application icon theme used by the launcher, Dock, and themed shell symbols. `$TESSERA_ICON_THEME` wins when set. Changes apply live. |
| `cursor_theme` | string | `"default"` | SVG cursor theme for the software cursor on direct display, resolved through the freedesktop cursor spec. `cursors/<name>.svg` is compiled in process at the output's own scale, honouring the art's `data-hotspot-x`/`data-hotspot-y`; a pre-baked `cursors/<name>.png` in the same theme wins as the artist's own override. A conventional Xcursor binary theme resolves but contributes nothing, logs how many of its directories contributed, and falls back to the bundled art. `$XCURSOR_THEME` wins when set. Built-in `tessera-user-light` and `tessera-user-dark` need no installation; legacy `Tessera` selects the light variant. Unresolved shapes fall back to `tessera-user-light`. AI feedback uses separate sprites whose polarity follows the shell foreground. |
| `cursor_size` | integer | `24` | Cursor size in logical pixels, 8–128. `$XCURSOR_SIZE` wins when set. |
| `window_decorations` | string | `"borderless"` | Decoration ownership for Wayland toplevels. `"borderless"` makes Tessera own window controls without drawing per-window title bars; `"client-side"` asks applications to draw their own frames. |
| `window_shadow` | string | `"resize"` | Compositor drop-shadow style for floating windows (ADR-0139). `"resize"` draws the historic 4-px stroke shadow; `"soft"` renders a blurred shadow through the Optics shadow operator (rounded-rect mask, Gaussian blur, downward offset; focus raises its opacity); `"none"` disables shadows. Tiled, maximized, fullscreen, and minimized windows never cast one. |

```toml
[ui]
reduced_motion = true
icon_theme = "Papirus-Dark"
cursor_theme = "Bibata-Modern-Ice"
cursor_size = 24
window_decorations = "borderless"
```

Application icon themes are searched under `$HOME/.icons`,
`$XDG_DATA_HOME/icons` (normally `~/.local/share/icons`), and each
`$XDG_DATA_DIRS/icons` directory. A named theme directory must contain a
valid `index.theme`. Theme inheritance and the final `hicolor` fallback
follow the freedesktop Icon Theme Specification.

`reduced_motion` is the single switch for animation policy; individual
effects do not override it. Changes to `window_decorations` reconfigure
existing decoration-aware Wayland windows as well as newly created windows.

## Input

The `[input]` section carries the seat's device policy in three tables:
`[input.keyboard]`, `[input.mouse]`, and `[input.touchpad]`.
[Settings → Input](settings.md) submits the complete profile to the compositor, which
persists it without replacing comments or unrelated sections. In a nested
session the outer compositor owns the physical devices, so changes are saved
for the next direct session.

### Keyboard

The compositor does not repeat keys itself; it advertises these values as
`wl_keyboard.repeat_info` and clients repeat locally.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `repeat_rate` | integer | `25` | Repeats per second, `0` to disable repetition. At most `150`. |
| `repeat_delay_ms` | integer | `250` | Milliseconds a key is held before repeating starts. `1`–`2000`. |

```toml
[input.keyboard]
repeat_rate = 30
repeat_delay_ms = 200
```

### Mouse

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `natural_scroll` | boolean | `false` | Move content in the same direction as the wheel. |
| `pointer_speed` | float | `0.0` | libinput acceleration speed from `-1.0` (slowest) to `1.0` (fastest). |
| `scroll_speed` | float | `1.0` | Multiplier applied to wheel motion. `0.1`–`10.0`; `1.0` leaves device motion untouched. |

```toml
[input.mouse]
natural_scroll = false
pointer_speed = 0.0
scroll_speed = 1.0
```

### Absolute input mappings

Touchscreens, graphics tablets, and absolute pointers normalize their range
across the whole output before compositing. Bind a device to a connector when
that is wrong, especially for a mirrored TV with letterbox bars:

```toml
[[input.mapping]]
device = "Wacom One by Wacom S"   # libinput name, or stable sysname
output = "HDMI-A-1"               # connector from `tessera display`
```

The binding is resolved against the live output set on every event. Coordinates
inside a letterbox bar clamp to the nearest visible edge. Relative pointer
motion is never remapped, even for a device that also emits absolute events.
Without a binding, absolute devices keep the historical whole-union mapping.
Input Settings preserves these entries when it saves pointer or keyboard
preferences; it does not yet provide a visual device picker.

### Touchpad

Applied live to every libinput touchpad in a direct DRM session.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `natural_scroll` | boolean | `true` | Move content in the same direction as the fingers. |
| `tap_to_click` | boolean | `true` | Map a light tap to a primary-button click. |
| `tap_and_drag` | boolean | `true` | Start dragging when a finger stays down after a tap. |
| `drag_lock` | boolean | `false` | Keep a tap-drag active briefly after the finger lifts. |
| `disable_while_typing` | boolean | `true` | Suppress accidental touchpad input while typing. |
| `pointer_speed` | float | `0.0` | libinput acceleration speed from `-1.0` (slowest) to `1.0` (fastest). |
| `scroll_speed` | float | `1.0` | Multiplier applied to touchpad scroll motion. `0.1`–`10.0`. |
| `scroll_method` | string | `"two-finger"` | `"two-finger"` or `"edge"`. Unsupported methods fall back to one supported by the device. |

```toml
[input.touchpad]
natural_scroll = true
tap_to_click = true
tap_and_drag = true
drag_lock = false
disable_while_typing = true
pointer_speed = 0.2
scroll_speed = 1.0
scroll_method = "two-finger"
```

Unsupported controls are disabled when a physical device reports its
capabilities. The selected values remain the device profile and will be
applied after hotplug when a compatible touchpad appears.

## Idle and Locking

The `[idle]` table holds an `active` login default and 1–32 named
`profiles`. Names are case-sensitive and unique. Use 1–40 characters without
control characters or leading or trailing whitespace. Each profile contains
two complete policies. The host selects one based on external power.

| Field | Plugged in | On battery | Meaning |
|---|---|---|---|
| `enabled` | true | true | Enable automatic actions. Manual lock and lock before sleep always remain available. |
| `dim_after_seconds` | 300 | 120 | Inactivity before reducing brightness |
| `dim_percent` | 30 | 20 | Backlight target, 1–100. Never raises a lower level. |
| `lock_after_seconds` | 600 | 300 | Inactivity before requesting a secure lock |
| `off_after_lock_seconds` | 30 | 15 | Delay from a confirmed lock or subsequent locked input |
| `suspend_after_seconds` | 0 | 0 | Inactivity before requesting suspend behind a confirmed lock |

The table describes the `recommended` profile. `energy-saver` changes only
suspend to 3600 seconds on external power and 900 on battery. Both profiles
are editable. An explicit list replaces the supplied profiles.

Zero disables a timer. Positive times are at most 604800 seconds. Enabled
dim, lock and suspend times must increase in that order. Suspend requires
automatic lock. Blanking also works after a manual lock when auto-lock is
disabled. No power action precedes secure confirmation.

```toml
[idle]
active = "work"

[[idle.profiles]]
name = "work"

[idle.profiles.plugged_in]
enabled = true
dim_after_seconds = 300
dim_percent = 30
lock_after_seconds = 600
off_after_lock_seconds = 30
suspend_after_seconds = 0

[idle.profiles.battery]
enabled = true
dim_after_seconds = 120
dim_percent = 20
lock_after_seconds = 300
off_after_lock_seconds = 15
suspend_after_seconds = 0
```

Old flat `[idle]` tables with explicit settings load as `imported` on both
sources, including the historical 1800-second suspend default when omitted.
The old absolute blanking timeout becomes the difference from the lock
timeout. Saving power settings writes the new schema. Omit `[idle]` for
factory defaults.

Control Center and `tessera system power-profile <name>` select a profile
until the next login or a change to the profile collection. A change in the
effective policy starts fresh timers. Application idle inhibitors pause
unlocked inactivity timers. Releasing the last inhibitor starts a fresh
interval. Manual lock and lock before sleep bypass those inhibitors.

In a nested session, locking remains active but the outer desktop retains
brightness, physical output-power, and suspend ownership. The dim,
display-off, and suspend stages are therefore not executed by the nested
session.

See [How to Configure Locking and Idle](../how-to/lock-and-idle.md) for the
panel workflow and
[ADR-0078](../adr/0078-out-of-process-idle-and-session-lock.md) for the
security boundary.

## System sounds

These are the defaults. Changes take effect on configuration reload.

```toml
[sounds]
theme = "classic"
enabled = true
volume = 50
adjustments = true
battery = true
notifications = false
screenshots = false
workspaces = false
```

Open **Settings → Sound** or run `tessera-settings sound` to edit these
values. Changing the theme or effect volume plays a sample when permitted.
With `workspaces = true`, visible workspace slides play a cue near the end
of their travel. Reduced motion suppresses the slide and its cue.

Choose `"classic"` for a bright, quick attack or `"soft"` for lower pitches,
a gentler onset and a quieter peak. Changing the theme cancels pending
sounds. With `screenshots = true`, a screenshot initiated through the UI
or a keyboard shortcut plays a cue once the file is saved. IPC captures
and clipboard-only transfers stay silent.

`volume` scales the authored sound from 0 to 100 percent independently
of the system output level. Set `enabled = false` or `volume = 0` for
silence. Adjustments include Control Center and ordinary CLI volume
changes and unmuting. Authenticated agent volume commands stay silent.
Battery cues follow the thresholds below.

With `notifications = true`, new posts (including IPC posts) play a chime.
The same switch enables Wi-Fi and Bluetooth connection sounds. Two notes
identify Wi-Fi and three identify Bluetooth. Rising notes signal a new
link and falling notes signal a disconnection. Initial device lists,
scans and the first snapshot after service recovery stay silent. Repeated
posts and link changes are rate-limited independently.

Do Not Disturb silences all categories. Sounds are suppressed while locked,
inactive, in a protected prompt, in preview, or when the output level is
unknown, zero or muted. Missed sounds are discarded.

## Battery

The `[battery]` table configures the low-battery warnings on devices with a
battery. Each threshold fires one modal alert per discharge cycle — a
centered panel that captures the keyboard and pointer until dismissed; it is
not a notification and is not affected by do-not-disturb. Charging clears
the cycle, so the next discharge warns again. Changes apply on live reload.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `warn_at` | array of integers | `[20, 5]` | Discharge percentages that raise the alert, highest first. The lowest value uses the critical wording and fill. An empty list disables the feature. |

Each value must be between 1 and 99, and the list must be strictly
descending (duplicates are rejected).

```toml
[battery]
warn_at = [20, 5]
```

## Night Light

The `[night_light]` table schedules a display color-temperature shift
(ADR-0129). While active, the compositor programs a per-channel gain ramp
into each CRTC's gamma table — a KMS-level adjustment with zero
render-pipeline cost, applied live on a one-second cadence with a gradual
fade. Changes apply on live reload.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `enable` | boolean | `false` | Master switch. Without a schedule, enabling warms the outputs permanently. |
| `temperature` | integer | `4000` | Color temperature in Kelvin while active, 1000–10000. Lower is warmer; 6500 is neutral daylight. |
| `start` | string | unset | Fade-in start, local `"HH:MM"` (24-hour). Requires `end`. |
| `end` | string | unset | Fade-out start (return to neutral), local `"HH:MM"`. An overnight window (`start` later than `end`) is honored. |
| `fade_seconds` | integer | `1200` | Duration of the temperature fade in seconds. |

```toml
[night_light]
enable = true
temperature = 3400
start = "19:00"
end = "07:00"
```

## Cast

The out-of-process Miracast (Wi-Fi Display) service (ADR-0188, ADR-0192,
ADR-0338). The `[cast]` schema remains valid in `tessera-config` in all builds,
while compositor supervision (`tessera-castd`) and the `tessera-settings cast`
page are opt-in compile-time modules requiring `--features miracast`. When
enabled, the service owns discovery and sessions; the compositor starts and
supervises it and renders its `CastStatus`. **Miracast's source is the RTSP
server**: the service listens on `control_port` and the sink connects to it, so
the host firewall must accept inbound tcp/`control_port` on the P2P interface.

```toml
[cast]
# Validated end-to-end against the reference Skyworth A3F: CEA 720p30.
# Fallback when the receiver omits video capabilities.
video_formats = "38 00 01 01 00000020 00000000 00000000 00 0000 0000 00 none none"
# "desktop" (ScreenCast portal + VA-API) or "pattern" (test pattern).
source = "desktop"
# "source" (default) drives M1–M6 and puts wfd_trigger_method: SETUP in M5;
# "sink" is Miracast's documented direction for sinks that send OPTIONS first.
opening = "source"
# Share system/microphone audio with the sink. Off by default: capturing the
# desktop's audio is an explicit privacy decision.
audio = false
# "system" (default sink monitor) or "microphone" (default source).
audio_source = "system"
# AAC-LC bitrate in kbit/s (32..=512).
audio_bitrate_kbps = 128
fps = 30
# The source's RTSP control port; the sink connects to it.
control_port = 7236
# RTP port used when the sink does not name one.
rtp_port = 19000
settle_seconds = 4
session_timeout_seconds = 60
```

| Field | Default | Validation |
|-------|---------|------------|
| `video_formats` | the validated 720p30 value above | At most 1024 printable ASCII bytes, no CR/LF/NUL. Empty refuses a session. |
| `source` | `"desktop"` | `"desktop"` or `"pattern"`. |
| `opening` | `"source"` | `"sink"` or `"source"`. |
| `audio` | `false` | Boolean; opt-in. |
| `audio_source` | `"system"` | `"system"` or `"microphone"`. |
| `audio_bitrate_kbps` | `128` | 32..=512. |
| `fps` | `30` | 1..=120. |
| `control_port` | `7236` | 1024..=65535. |
| `rtp_port` | `19000` | 1024..=65535. |
| `settle_seconds` | `4` | 0..=60. |
| `session_timeout_seconds` | `60` | 1..=600. |

Open `tessera-settings cast` to set a default or override a receiver after
connecting. Changes apply to the next connection. Each override replaces the
whole default policy. Omit `peak_mbps` for automatic rate adjustment, or
choose 1–20 Mbit/s. Omit `timing` to follow the priority. An unavailable saved
timing falls back to the priority. See [ADR-0330](../adr/0330-miracast-video-policy.md).

```toml
[cast.video.default]
priority = "auto" # auto, quality, motion, low-latency

[cast.video.devices."02:00:00:00:00:01"]
priority = "low-latency"
timing = { width = 1280, height = 720, fps = 60 }
peak_mbps = 3
```

The source-driven path always includes `wfd_trigger_method: SETUP` in M5 and
answers the sink's `SETUP` with a `Transport` header; there is no separate
trigger setting. The compositor passes these values to `tessera-castd` on spawn.

Audio is opt-in: with `audio = false` the source advertises
`wfd_audio_codecs: none` and sends video only. With `audio = true` it echoes the
sink's AAC codec in M5, captures the selected PipeWire node (`system` is the
default sink monitor, `microphone` the default source), encodes AAC-LC 48 kHz
stereo, and interleaves it into the same MPEG-TS/RTP flow. The default sink must
not be muted; the capture target is resolved at session start. See
[Miracast Source §7.5](../explanation/miracast-source.md#75-audio) for the
capture, grouping, pre-roll, and validation details.

## Network

The station-network service (ADR-0242). The compositor supervises
`tessera-networkd`, which owns the system D-Bus connection, and renders the
service's backend-neutral snapshot. The compositor itself never opens
Kestrel or NetworkManager.

```toml
[network]
# Auto tries NetworkManager only if Kestrel is absent.
# Explicit choices require the named service to be running.
# The network service never starts a manager.
backend = "auto"
```

| Field | Default | Validation |
|-------|---------|------------|
| `backend` | `"auto"` | `"auto"`, `"kestrel"` or `"networkmanager"`. The mock backend is reserved for preview and tests. |

`auto` never starts a radio manager: a stopped or broken higher-priority
manager is reported as unavailable with a reason, and the service does not fall
through unless the service is genuinely not running. The choice is read at
session start, so changing it takes effect on the next session.

## Compositor Scheduling

The `[compositor]` table protects the compositor's single frame loop from CPU
starvation under a saturating workload (a `cargo build`, a desktop-app scan, an
icon-decode storm). The frame loop runs on one event-loop thread; if that
thread shares a runqueue with a greedy worker, the frame cadence collapses and
the whole desktop (cursor, windows, shell chrome) stutters. These knobs apply
the display-server best-practice schedule: raise the frame thread's priority,
pin it to a dedicated CPU, and lock its memory so swap latency never reaches
the frame path.

Scheduling is **on by default** and degrades gracefully: when the kernel or the
serviced environment forbids realtime, the compositor keeps running at the
inherited scheduling class instead of failing to start. It does not degrade
silently — at startup it reads the *effective* `RLIMIT_RTPRIO`,
`RLIMIT_NICE`, `RLIMIT_MEMLOCK`, and `CAP_SYS_NICE`, and if any of them is
short of what the plan needs it logs one line naming the missing privilege and
the exact remediation (ADR-0280, ADR-0302). The per-syscall rejections that
follow stay at debug level; they are the consequence, not the diagnosis.

Only the compositor's single frame thread enters bounded realtime (`SCHED_RR |
SCHED_RESET_ON_FORK`), guarded at `run_loop` entry by a kernel `RLIMIT_RTTIME`
watchdog (500 ms soft / 1000 ms hard) whose `SIGXCPU` handler demotes a runaway
loop cleanly back to `SCHED_OTHER` instead of killing the session. Frame feeders
(capture encoding, wallpaper video decode) and `tessera-shell` stay in
`SCHED_OTHER` at `nice -5`, IPC and ordinary apps run at `nice 0`, and
background probes run at `nice +10` (ADR-0305).

```toml
[compositor]
realtime = true # master switch for the privileged half of the plan

[compositor.scheduling]
pin_frame = false   # pin the frame loop to its own logical CPU (off: see below)
pin_cpu = 3         # optional: specific CPU index (default: preferred P-core)
rt_priority = 10    # SCHED_RR level, 1..=99
frame_nice = -10    # frame thread nice; applies in both scheduling classes
watchdog_ms = 100   # stall budget before a frame-stall warning is logged
memory_lock = "current" # "current" | "all" | "off"
```

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `[compositor] realtime` | bool | `true` | Master switch for the *privileged* half: `SCHED_RR`, the dedicated CPU pin, and GPU preemption diagnosis. Off drops realtime/pin and keeps `frame_nice`. |
| `scheduling.pin_frame` | bool | `false` | Pin the frame loop to a dedicated logical CPU; background threads fan out across the rest. |
| `scheduling.pin_cpu` | integer | auto | Specific logical CPU for the frame loop when `pin_frame` is on. |
| `scheduling.rt_priority` | integer | `10` | `SCHED_RR` priority, `1..=99`. Keep below the kernel's critical tasks. |
| `scheduling.frame_nice` | integer | `-10` | Frame-thread `nice`. Applied in **both** classes, so an unprivileged or nested session still wins against a compile. |
| `scheduling.watchdog_ms` | integer | `100` | If the frame loop stalls longer than this, the compositor logs a per-stage breakdown warning and records the stall for `tessera system frame-stats`. Active even when `realtime = false`; `0` disables the watchdog. |
| `scheduling.memory_lock` | string | `"current"` | How much memory to `mlockall`: `current` (startup resident set), `all` (also every future page), `off`. |

`pin_frame` is off by default. The frame loop is one serial thread whose frame
is a burst of CPU work — scene observation, layout, draw encoding — and a
one-CPU affinity mask removes the scheduler's ability to give that burst a
second core when it needs one. What protects the loop from a `cargo build` is
its priority (`realtime`/`frame_nice`) plus `CPUWeight=1000`, which applies on
whichever core it runs on. Enable pinning when the loop's worst case has been
measured to fit one core and jitter matters more than throughput.

`memory_lock = "all"` (`MCL_FUTURE`) is a process-wide commitment: it also
removes the kernel's ability to reclaim this process's pages, so the
compositor's own growth becomes unreclaimable during exactly the memory
pressure a compile creates. The default (`"current"`) locks only the startup
resident hot set, complemented by a 256 MiB cgroup v2 `MemoryLow=256M` reclaim
floor propagated through the entire ancestor chain (`user.slice` →
`user-.slice` → `user@.service` → `session.slice` → `tessera.service`,
ADR-0305).

The CPU and memory limits must be granted one level **above** the compositor's
own unit. `LimitRTPRIO`, `LimitNICE`, `LimitMEMLOCK`, and `LimitRTTIME` on
`data/systemd/user/tessera.service.in` only request a ceiling: a process can
never raise a limit above its parent's hard limit, and the parent of every user
unit is the systemd user manager (`user@UID.service`), which logind starts with
the PAM defaults `0 / 0 / 8 MiB`. The shipped
`data/systemd/system/user@.service.d/50-tessera-compositor-limits.conf`
raises the manager itself to `LimitRTPRIO=50`, `LimitNICE=-15`,
`LimitMEMLOCK=512M` (bounded to avoid granting unlimited memory locking to
every user process), `LimitRTTIME=2000000` (2 s realtime spin ceiling), and
`MemoryLow=256M`, paired with `MemoryLow=256M` drop-ins on `user.slice` and
`user-.slice` plus `data/systemd/user/session.slice.d/50-tessera-compositor.conf`
(`CPUWeight=1000` and `MemoryLow=256M`, ADR-0305, ADR-0306).

For hardware GPU preemption (`VK_QUEUE_GLOBAL_PRIORITY_HIGH`/`REALTIME`), Linux
DRM Vulkan drivers require `CAP_SYS_NICE` rather than `RLIMIT_RTPRIO`. Grant
narrow file capabilities at install time with `sudo setcap cap_sys_nice+ep
/usr/bin/tessera` (and optionally `/usr/bin/tessera-shell`; never `+eip` and
never `AmbientCapabilities` on `user@.service`). Both processes consume
`CAP_SYS_NICE` only during early startup and permanently clear all capability
sets via `capset(2)` before spawning worker threads or child processes
(ADR-0305).

Verify a live session rather than the unit files:

```bash
grep -E 'Max realtime priority|Max nice priority|Max locked memory' \
  "/proc/$(pgrep -x tessera)/limits"
grep -E '^Cap(Inh|Prm|Eff|Amb):' "/proc/$(pgrep -x tessera)/status"
```

`systemctl show` reports the unit's *request*, not the kernel's answer, so it
cannot confirm the grant.

Running the compositor outside the unit (bare TTY, nested development) inherits
whatever the shell was given. A nested session additionally drops the realtime
class and the CPU pin — it must not take either from the outer compositor that
is compositing it — but keeps `frame_nice`, which is the protection that
survives without any privilege.


## Screenshots

The `[screenshot]` table controls where Aperture (the interactive screenshot
selector) writes PNG files and whether saved screenshots include the cursor. Changes
apply on live reload. After a successful interactive capture, the compositor
also publishes `image/png` and `text/uri-list` to the physical human seat's
clipboard. IPC and Interaction Domain captures do not modify that clipboard.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `save_dir` | string | `$XDG_PICTURES_DIR/screenshots` | Directory for timestamped screenshots. `$XDG_PICTURES_DIR` comes from `user-dirs.dirs` (the `xdg-user-dir PICTURES` value), then the `XDG_PICTURES_DIR` environment variable, then `~/Pictures`, so a localized or user-moved Pictures directory is honored. |
| `include_cursor` | boolean | `true` | Include the physical-seat cursor in saved screenshots. This does not affect output-capture or screencast IPC. |

```toml
[screenshot]
save_dir = "/home/alice/Pictures/screenshots"
include_cursor = true
```

## Appearance

The `[appearance]` table holds desktop-wide color, contrast, and typography
preferences. The compositor combines it with `[ui]` and startup overrides
into one effective profile used by chrome and the Settings IPC. The portal
subscribes to that profile and exports its standard and toolkit-compatible
projections. See
[ADR-0072](../adr/0072-desktop-preference-authority-and-toolkit-compatibility.md).

Changes apply on live reload. The Settings Appearance page writes the
`[appearance]` and
preference-related `[ui]` fields as one validated transaction.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `color_scheme` | string | `"system"` | `system` advertises no preference (portal `color-scheme` 0); `dark` and `light` map to 1 and 2. |
| `theme` | string | unset | Select a [color theme](#color-themes) by name. |
| `accent_color` | string | unset | sRGB `#RRGGBB` override for both schemes. When unset, chrome uses the theme accent and the portal omits `accent-color`. |
| `contrast` | string | `"normal"` | `normal` advertises no special contrast preference; `high` requests high contrast. |
| `material` | string | `"opaque"` | The material every chrome surface is drawn in: the Dock, Control Center, notifications, alerts, prompts and menus switch together. `opaque` is a solid neutral body; `translucent` is a uniformly see-through body with no blur; `frosted` and `liquid-glass` sample and filter the content beneath. This is a preference. The compositor draws the cheapest of it and every ceiling in force: high contrast (`contrast = "high"` or `[accessibility.visual] high_contrast`) always draws `opaque`. `frosted` and `liquid-glass` capture and blur the desktop beneath each body, which costs GPU time on every frame that repaints near chrome; if the capture fails, the session falls back to `translucent`. The log names the ceiling or fallback when one applies. See [ADR-0252](../adr/0252-chrome-materials-are-one-swappable-shell-wide-choice.md) and [ADR-0253](../adr/0253-a-backdrop-capture-beneath-chrome-draws-the-glass-materials.md). |
| `material_power` | table | see below | Automatic power ceilings on `material`. See [Material power rules](#material-power-rules). |
| `font_name` | string | `"Sans 10"` | Proportional interface font description exported to compatible GTK applications. |
| `monospace_font_name` | string | `"Monospace 10"` | Monospace interface font description exported to compatible GTK applications. |
| `text_scale` | float | `1.0` | Text scaling multiplier from 0.5 through 3.0. |

```toml
[appearance]
color_scheme = "dark"
accent_color = "#3584E4"
contrast = "normal"
material = "translucent"
font_name = "Inter 11"
monospace_font_name = "Iosevka 11"
text_scale = 1.0
```

### Color themes

Set `theme = "forest"` or `theme = "ocean"` in the existing `[appearance]`
table. Both ship with Tessera. Remove `theme` and `accent_color` to return to
the standard palette. Settings → Appearance lists built-in themes and the
active custom theme. Selecting a theme or changing the accent, scheme
or contrast previews the change in the Settings window. Apply publishes
the change to the desktop. Revert discards the draft. Clear the accent
field to follow the selected theme again.

For a custom theme, save a file such as `themes/pine.toml` beside
`config.toml` and set `theme = "pine"`. Use 1–64 ASCII letters, digits,
hyphens or underscores. Bundled names (`default`, `forest`, `ocean`) are
reserved and take precedence over files. The theme has its own required
`schema_version = 1`, independent of the main configuration version.
Both variants need all four keys shown below. Each may also set `success`,
`warning` and `danger`. Omitted status colors inherit the default variant.

```toml
schema_version = 1

[dark]
accent = "#64D9A2"
background = "#101C19"
surface = "#1B3028"
foreground = "#E4F6EB"

[light]
accent = "#086344"
background = "#E6F4EC"
surface = "#F7FFFA"
foreground = "#10281B"
```

Use opaque sRGB `#RRGGBB`. Keep relative luminance of both planes at
or below 0.08 in dark mode and at or above 0.75 in light mode. These
bounds preserve the polarity of built-in controls. Foreground contrast
must reach 4.5 to 1 against both planes. Tessera adjusts the displayed
accent toward white or black when needed for legibility. The stored
value stays unchanged.

The configuration worker watches the selected file, including atomic
replacements. A missing or invalid theme file produces a warning. Tessera
keeps the last usable palette during reload and uses the default palette
on startup. Other settings still apply, including an explicit `accent_color`.
Fixing the file restores the requested theme automatically. Run `tessera config validate`
to check both files offline. It reports a broken reference as an error even
when the running desktop has a usable fallback. Settings never
rewrites a theme file. Invalid identifiers in `config.toml` remain main
configuration errors.

### Material power rules

`[appearance.material_power]` caps the material while the machine is
running on power it should save. Each rule names the most expensive
material drawn in that state. A rule can only lower `material`, never
raise it, so `liquid-glass` means "no limit". Changes apply as soon as
the power state changes, and Settings → Appearance says when a rule is
lowering the material. See
[ADR-0252](../adr/0252-chrome-materials-are-one-swappable-shell-wide-choice.md).

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `on_battery` | string | `"liquid-glass"` | While a system battery is discharging and no mains or USB supply is online. Also editable in Settings → Appearance → On battery. |
| `low_battery` | string | `"translucent"` | While on battery at or below `low_battery_percent`. |
| `low_battery_percent` | integer | `20` | The low-battery line, 1 through 99. |
| `power_saver` | string | `"translucent"` | While the firmware power profile is `low-power` (power-profiles-daemon's power-saver mode), on any power source. |

```toml
[appearance.material_power]
on_battery = "translucent"
low_battery = "opaque"
low_battery_percent = 15
power_saver = "translucent"
```

## Displays

The `[display]` table chooses how connectors without an explicit
`[[output]] role` join the desktop (ADR-0243):

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `topology` | string | `"mirror"` | `"auto"` mirrors the first external display smaller than the primary panel (or equal-sized when the primary is internal) and extends larger ones or equal-sized external pairs; `"extend"` always extends; `"mirror"` makes every non-primary physical output a mirror of the primary. Explicit per-connector roles always win. |

```toml
[display]
topology = "mirror"
```

`auto` is a first-connect heuristic, not a policy that re-evaluates a
connector the user has already configured: applying a role in Settings writes
an explicit `[[output]]` entry, which then wins on every later connection. Select
**Automatic** in Settings (or remove the `role`/`mirror_of` keys) to return the
connector to the policy.

## Outputs

Each `[[output]]` table overrides one aspect of a connector's
backend-reported geometry or its topology role (ADR-0028, ADR-0243). Only
`connector` is required; an
entry that sets no override is rejected as having no effect. An entry
whose connector is not currently plugged in is ignored until the
connector appears. Duplicate entries for one connector resolve
last-wins.

Direct DRM sessions calculate the backend scale automatically from the
selected mode and validated EDID physical dimensions. The recommendation is
always an **integer** (ADR-0184): the ladder picks the largest step in 1–4
whose resulting logical density stays at or above 105 PPI for internal eDP,
LVDS, and DSI panels, or 80 PPI for external displays. That produces 100% for
ordinary panels and 200% for dense ones — the mainstream desktop defaults.
Missing, inconsistent, or implausible physical dimensions fall back to 1.0.
Nested sessions retain the scale reported by the outer compositor.

An integer recommendation is not a cosmetic choice. `wl_output.scale` is an
integer, and any client that does not bind `wp_fractional_scale_v1` — GLFW (and
therefore most games), Xwayland, and every toolkit that has not adopted
fractional scale — renders at `ceil(scale)` times its logical extent. A
fractional recommendation would make those clients allocate a buffer larger
than the output mode (1.78× the pixels at 150%, 2.56× at 125%) and would leave
that buffer geometrically unable to match the mode, so direct scanout could
never engage for them.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `connector` | string | required | The backend's connector name, as shown by `tessera display` (e.g. `"DP-1"`, `"HDMI-A-1"`, `"nested"`). |
| `role` | string | follows `[display] topology` | `"extend"` or `"mirror"`. A mirror shares its source output's workspace, logical rect, input mapping, and capture geometry. |
| `mirror_of` | string | required with `role = "mirror"` | Source connector. The source must be a live physical output with role `"extend"`; self-mirrors and mirror chains are rejected. |
| `scale` | float | automatic on DRM; host-reported when nested | Output scale override, 0.25–4.0. Integer scales advertise through `wl_output`; fractional scales through `wp_fractional_scale_v1`. A fractional override logs a warning: clients without `wp_fractional_scale_v1` render at `ceil(scale)` and cannot be scanned out directly. Applied live on reload. |
| `mode` | string | highest pixel count and refresh rate | Requested display mode, `"WxH"` or `"WxH@Hz"` (e.g. `"2560x1440@144"`). Without `@Hz` the highest-refresh mode of that size is used. A mode the connector does not advertise falls back to the highest-pixel mode at its highest refresh rate with a log warning. Direct DRM sessions apply changes live after the current page flip retires; nested sessions remain host-managed. |
| `position` | table | backend arrangement | Top-left of the output in the global logical layout, written `position = { x = 1920, y = 0 }`. Applied live on reload. |
| `transform` | string | `normal` | Output transform: `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, `flipped-270` (the `wl_output` underscore spellings are also accepted). Applied under the DRM backend (ADR-0273): the output composes upright and is rotated once into its panel, the logical size swaps for `90`/`270`, clients are told through `wl_output`, and touch and tablet input rotate with it. Mirrors and outputs that a mirror copies stay untransformed, as does the nested backend; those cases log a warning. |
| `primary` | boolean | `false` | Whether this output is the primary (focused) one. When several entries claim primary, the first in the backend's output order wins. Applied live on reload. |
| `hdr` | boolean | `false` | Allow HDR (BT.2020 PQ) output on this connector (ADR-0129). Each output resolves its own pipeline (ADR-0274): HDR when it opts in here and its EDID advertises ST 2084, otherwise at least 10-bit deep color. The shared framebuffer runs the lowest pipeline across all outputs; an extended output that no mirror copies runs its own higher pipeline on its own target when its primary plane scans 10-bit. HDR commits program the connector `Colorspace`/`HDR_OUTPUT_METADATA`/`max bpc` properties. |
| `deep_color` | boolean | `false` | Allow a 10-bit deep-color (RGB10A2-class) framebuffer in SDR for reduced banding. Each output resolves its own pipeline (ADR-0274); an extended output that no mirror copies runs it on its own target when its primary plane scans 10-bit, even if other outputs stay SDR. |
| `vrr` | `"off"`, `"on"`, or `"auto"` | `"off"` | Adaptive sync (variable refresh rate) on connectors that report `vrr_capable`. `auto` engages it only while a fullscreen window owns the output (games, video; not a fullscreen still image), so the ordinary desktop keeps a fixed rate. Ignored on connectors without VRR support (ADR-0272). |
| `icc_profile` | string | unset | Path to this output's ICC display profile (matrix+TRC profiles). The framebuffer is then written in the display's actual color space — exact for a single-output session, an approximation across mixed displays. LUT-only profiles and HDR mode are ignored with a log warning. |
| `sdr_white_nits` | float | `203.0` | Target SDR white luminance in cd/m² (nits) in HDR mode (ITU-R BT.2408). Valid range is `80.0` through `500.0`. |

```toml
[[output]]
connector = "DP-1"
mode = "2560x1440@144"
primary = true

[[output]]
connector = "HDMI-A-1"
role = "mirror"
mirror_of = "DP-1"
```

A mirror has no independent `scale` or `position`: it follows the source's
logical extent. `mode` still selects the mirror connector's own native mode,
and the KMS plane scales the source region into that mode while preserving
aspect ratio (centered black bars on a mismatched aspect). Remove
`role`/`mirror_of` to return the connector to the `[display] topology` policy,
or set `role = "extend"` to pin extension.

Run `tessera display` to see the modes each connector advertises; the
`mode` value must match one of them (resolution exactly, refresh to the
nearest whole hertz).

The Settings Display page (`tessera-settings display`) submits edits for
these same `[[output]]` entries through the compositor. It can select a
connected output, choose **Automatic**, **Extend desktop**, or
**Mirror another display**, choose an advertised resolution and refresh rate, set fractional scale, select
the primary output, and place an extended output to the right, left, above,
below, or at custom logical coordinates. Existing comments, unrelated
settings, and `transform` values are preserved.

## Dock

The `[dock]` table controls persistent application pins and the minimize
flight effect. Changes apply on live reload. Each value matches a
desktop-file id, desktop-file stem, `StartupWMClass`, or icon name,
case-insensitively.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `pinned` | array of strings | `[]` | Persistent applications shown in the listed order. An empty array leaves only the `Applications` tile plus transient running applications. |
| `autopopulate` | boolean | `false` | Whether an empty `pinned` list auto-selects up to 12 applications with decoded icons. Manual pin or unpin actions write this as `false`. |
| `position` | string | `"bottom"` | Screen edge the dock anchors to: `"bottom"`, `"top"`, `"left"`, or `"right"`. The dock is horizontal on `top` and `bottom` and vertical on `left` and `right`. |
| `minimize_animation` | string | `"genie"` | The effect played when a window minimizes into its dock tile (and, reversed, when it restores): `"genie"` funnels the window's lower edge into the icon first, `"scale"` shrinks the window uniformly into the icon, and `"suck"` collapses it into the icon's centre with accelerating ease-in. Also selectable on the Settings Dock page. |

```toml
[dock]
pinned = ["foot.desktop", "firefox", "org.gnome.Nautilus"]
position = "bottom"
minimize_animation = "genie"
```

Dock visibility is adaptive rather than manually toggled: the dock stays visible
while unobstructed, hides automatically when a maximized or overlapping window
covers its strip (leaving nothing on screen until summoned by its edge
[Hot Zone](#hot-zones)), and stays silent in fullscreen. Run
`tessera config migrate` to remove obsolete `[dock]` `autohide`,
`autohide_timeout`, or `autohide_dwell` keys from older configuration files.

Pinned applications stay on the left of the dock; running applications that
are not pinned appear on the right of a divider and disappear again when their
last window closes. Right-click a dock tile and select `Keep in Dock` or
`Remove from Dock` to change this list from the desktop; the compositor writes
the result back to this file and sets `autopopulate = false`.

Set `autopopulate = true` to opt into automatic selection when `pinned` is
empty. The first manual pin or unpin materializes the visible selection,
applies the requested change, and returns to explicit user-owned pins.

The application catalog is rescanned every five seconds. Installed, removed,
or edited desktop entries, including Flatpak exports, appear without
restarting tessera. The same refresh detects icon-theme, output-scale, and icon
file changes. Raster icons are decoded in process and SVG icons are compiled in
process by the same library that compiles cursors, so no external rasterizer
needs to be installed; an icon whose document cannot be parsed falls back to the
generic application glyph.

## Hot Zones

Use [Settings → Hot Zones](settings.md#hot-zones) to edit the bindings.
Applying changes leaves the proximity and dwell values below intact.

The `[hot_zones]` table binds actions to continuous normalized positions along
all four edges and to individual corners
([ADR-0326](../adr/0326-flexible-hot-zone-placement-and-overview-preview.md)).
Edge offsets run left to right across horizontal edges (`0.0` = start, `0.5` =
center, `1.0` = end) and top to bottom along vertical edges, and shrink
symmetrically to fit narrow displays without going dormant.

An unbound area is inert and never draws. Moving the pointer within
`proximity_px` of a bound zone fades in a thin affordance flush with the
screen edge. Only a narrow strip against the edge itself triggers, so window
controls near a screen edge stay clickable. Every zone is silent while a
fullscreen window owns the output or Pivot is open. A Dock zone also stands
down while the Dock is already showing on that edge. Changes apply on live
reload.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `proximity_px` | float | `48.0` | Pointer distance in logical pixels at which a bound zone's affordance begins to appear. Must be between `12.0` and `240.0`. |
| `hover_dwell_ms` | integer | `140` | Continuous time in milliseconds the pointer must rest in a `hover` zone's trigger strip before it fires. Must be between `20` and `2000`. |
| `[[hot_zones.binding]]` | array of tables | see below | Explicit zone bindings. When present, the list **replaces** the default mapping entirely. |

Each `[[hot_zones.binding]]` entry specifies **either** `edge` (with optional
`at`) **or** `corner`, plus a target:

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `edge` | string | omitted | `top`, `bottom`, `left`, or `right`. Mutually exclusive with `corner`. |
| `at` | float | `0.5` | Normalized offset along `edge` in `0.0..=1.0`. Only valid with `edge`. |
| `corner` | string | omitted | `top-left`, `top-right`, `bottom-left`, or `bottom-right`. Mutually exclusive with `edge`. |
| `target` | string | required | The primary action. |
| `secondary` | string | omitted | A different action for right-click. Requires a click trigger. |
| `trigger` | string | the target's default | `hover` fires after `hover_dwell_ms`; `click` fires on a press and release inside the trigger strip without dragging. |

| Target | Allowed places | Default trigger | Effect |
|--------|----------------|-----------------|--------|
| `dock` | edges only | `hover` | Reveals the Dock on the zone's edge. |
| `skylight` | any | `click` | Mounts Skylight: its moments appear at the mount, and a click opens or closes its card (time, workspace, battery). |
| `vista` | any | `click` | Toggles the Vista (window and workspace view). |
| `control-center` | any | `click` | Opens Control Center. |
| `notifications` | any | `click` | Opens Echo (notification history). |
| `show-desktop` | any | `click` | Shows the desktop. |
| `pivot` | any | `click` | Toggles Pivot. |

Without explicit bindings, the defaults follow `[dock] position`. The Dock
takes its own edge at `0.5`, and Skylight takes `top` at `0.5` (or `bottom`
when the dock is on top). Vista takes `top-left` and Show Desktop takes
`bottom-right`. The top edge at `at = 0.85` hosts the shared mapping:
left-click opens Control Center and right-click opens Notifications. Resting
the pointer on the trigger for 450 ms reveals a hint.

Each sheet follows its first primary binding, then its first secondary
binding, with the top-end fallback. Edge zones center the sheet on their
trigger tab and clamp it within reserved bounds; corner zones hug the
corner. This placement applies to keyboard shortcuts too. Banners always follow
Notifications. To separate the sheets, give each a primary binding on the desired edge.

Validation rejects entries that set both or neither of `edge`/`corner`,
out-of-range `at` values, duplicate corners, multiple Dock bindings, and
unsupported targets. A Dock binding on another edge moves the Dock there when
summoned. Omitting the Dock leaves an autohidden Dock without a pointer
trigger. Set `binding = []` under `[hot_zones]` to disable all perimeter
triggers.

This example keeps the bottom Dock and places both sheets at the top right.

```toml
[[hot_zones.binding]]
edge = "bottom"
at = 0.5
target = "dock"

[[hot_zones.binding]]
edge = "top"
at = 0.85
target = "control-center"
secondary = "notifications"

[[hot_zones.binding]]
corner = "top-right"
target = "control-center"
secondary = "notifications"
```

## Status readings

The display-only status HUD was removed (ADR-0213): the top of the screen
belongs to windows. Its readings now live in **Skylight** ([ADR-0312](../adr/0312-glance-hud-moments-and-a-clicked-card.md),
[ADR-0327](../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md))
and the Control Center:

- **Skylight** mounts at its configured Hot Zone (top-center by default). It
  shows brief, non-interactive moments when volume, brightness, workspace,
  battery, or media state changes, and opens a compact card (time, date,
  workspace dots, icon-only battery gauge and percentage) on click or
  double-tap `Super`.
- **Privacy indicator** ([ADR-0313](../adr/0313-privacy-indicator-outranks-every-presentation.md),
  [ADR-0327](../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md))
  sits centered on Skylight's mount as its non-collapsed resting state whenever
  screen capture, casting, microphone capture, or desktop control is live.
- **Notification history** opens with `Super+N`. The tray and quick settings
  live in Control Center (`Super+S` or a four-finger touchpad swipe down).
  See [Key Bindings](#key-bindings) and [System Shortcuts](keyboard-shortcuts.md).

`[hud]` is no longer a recognized table. A configuration that still carries it is
rejected with a diagnostic rather than silently honoured, so a stale setting
cannot leave you believing you configured a surface that no longer exists.

### Low-battery reporting

`[battery] warn_at` is graduated on purpose, and the two ends of the gradient are
reported differently (ADR-0214):

- every threshold **above the lowest** raises the transient reading;
- the **lowest** threshold raises the modal barrier, because that is the crossing
  after which the session ends.

A policy of `warn_at = [20, 5]` therefore produces one reading at 20% and one
barrier at 5%. The latch reports each threshold once per discharge cycle and
rearms when the machine is plugged in.

## Window Rules

Each `[[window_rule]]` table matches a toplevel when it first maps and
prescribes a placement action. The first matching rule applies; a rule with
no matchers matches nothing.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `app_id` | string | — | Match if the toplevel's `app_id` contains this, case-insensitively. |
| `title` | string | — | Match if the toplevel's `title` contains this, case-insensitively. |
| `workspace` | integer | — | Move the window to this 1-based workspace index on the focused output. Applied only if that workspace exists. |
| `role` | string | — | Force the layout role: `floating` or `tiled`. A `floating` window is exempt from tiling. |

When both `app_id` and `title` are set, both must match (AND). Rules apply at
first map; an `app_id`/`title` set after mapping is not re-evaluated yet.

```toml
[[window_rule]]
app_id = "firefox"
workspace = 2
role = "tiled"

[[window_rule]]
title = "calculator"
role = "floating"
```

## Interaction Domain Sandbox

`[interaction_domain_sandbox]` defines the resource budget for applications launched with
`LaunchInInteractionDomain`. `[[interaction_domain_sandbox.app]]` entries match an exact desktop-entry
id. Later matching entries override only the fields they contain. Budget
changes apply to new launches.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `memory_max_mib` | integer | `8192` | Hard cgroup memory limit in MiB, 256–1,048,576. Swap is disabled and an out-of-memory event kills the sandbox as one group. |
| `pids_max` | integer | `1024` | Hard cgroup process limit, 16–65,536. |
| `cpu_weight` | integer | `100` | cgroup CPU weight, 1–10,000. |
| `[[interaction_domain_sandbox.app]]` | array of tables | none | Exact per-desktop-entry overrides. |

Each `[[interaction_domain_sandbox.app]]` table requires `desktop_id`. The
resource-limit fields have the same types and bounds as the default table;
an omitted field inherits the default.

```toml
[interaction_domain_sandbox]
memory_max_mib = 8192
pids_max = 1024
cpu_weight = 100

[[interaction_domain_sandbox.app]]
desktop_id = "org.mozilla.firefox.desktop"
memory_max_mib = 4096
```

Schema version 2 removes `network`, `readable_paths`, `writable_paths`, and
the legacy `[realm_sandbox]` alias. They are rejected instead of silently
granting ambient authority. Sandboxed applications always receive a private
network namespace without resolver configuration and no host user-file
mounts. Exact filesystem or origin access must pass through a broker that
consumes an Actor-session resource grant; a capability ceiling or TOML entry
alone cannot make the resource reachable.

### Migrating Schema 1

Run `tessera config migrate [path]`; the path defaults to the standard XDG
Tessera configuration file. Migration is explicit and comment-preserving. It
creates a synchronized, non-overwriting `config.toml.schema-v1.bak`-style
backup with mode `0600` before atomically replacing the active file.

Safe resource limits under `[realm_sandbox]` are moved to
`[interaction_domain_sandbox]`. A legacy `network = true` or a non-empty
`readable_paths`/`writable_paths` value has no safe schema-2 equivalent and
therefore aborts migration with a diagnostic. Replace that ambient authority
with an exact runtime resource grant, then rerun migration. Loading and live
reload never perform migrations implicitly.

Interaction Domain launch requires `/usr/bin/bwrap`,
cgroup v2, and a Tessera systemd user service with delegated `cpu`, `memory`,
and `pids` controllers. Missing isolation or controller support rejects the
launch.

## Agent Authorization

The `[agent]` table holds runtime authorization policy for
capability-borrowing agents (ADR-0088). Capability ceilings, pairing
records, and remembered grants live in the compositor-held principal
registry and grant store under `$XDG_DATA_HOME/tessera/` — never in this
file. Manage them with `tessera permissions`; the Agent Workspaces
application shows the same state. The `[[agent.scope]]` declarations from
earlier versions were removed in protocol v18 and are rejected as unknown
fields.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `lockdown` | boolean | `true` | Strip privileged capabilities from connections that neither present a built-in scope nor pair as an agent. First-party owner tools use explicit built-in scopes. Set `false` only for compatibility with legacy unnamed local clients. |

```toml
[agent]
lockdown = true
```

Pairing prompts, capability ceilings, and runtime grants are enforced per
request by the IPC server. See the [tessera-mcp Bridge
Reference](tessera-mcp.md) for the agent-side contract.

## Audit (Observability Event Bus)

The startup-only `[audit]` table configures the in-memory FIFO ring buffer
backing Tessera's unified observability event bus ([ADR-0260](../adr/0260-unified-in-memory-observability-event-bus.md)).
Events are session-scoped and retained in memory without disk I/O or exclusive
file locking.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `capacity` | integer | `4096` | Maximum number of events retained in the in-memory FIFO ring buffer, `64`–`65536`. Oldest entries are evicted FIFO while sequence numbers stay strictly monotonic. |

```toml
[audit]
capacity = 4096
```

## IPC

The `[ipc]` table holds process-identity policy for the built-in IPC
scopes
([ADR-0128](../adr/0128-peer-identity-bound-built-in-scopes-and-capture-indicator.md)).
Every built-in scope has a compiled-in executable allowlist: a connection
naming the scope resolves only when the peer's canonicalized
`/proc/<pid>/exe` appears in the list. The compiled-in defaults are:

| Scope | Executables |
|-------|-------------|
| `atrium-portal` | `xdg-desktop-portal-atrium` in `/usr/bin`, `/usr/libexec`, `/usr/lib`, `/usr/local/bin` |
| `tessera-owner-admin` | `tessera` in `/usr/bin`, `/usr/local/bin`, plus the running `tessera` executable |
| `tessera-agent-admin` | `tessera` in `/usr/bin`, `/usr/local/bin`, plus the running `tessera` executable |
| `tessera-interaction-domain-admin` | `tessera` in `/usr/bin`, `/usr/local/bin`, plus the running `tessera` executable |
| `tessera-settings` | `tessera-settings` in `/usr/bin`, `/usr/local/bin`, plus the trusted sibling of the running `tessera` binary |
| `tessera-shell` | `tessera-shell` in `/usr/bin`, `/usr/libexec`, `/usr/local/bin`, plus the trusted sibling of the running `tessera` binary |
| `tessera-idle` | `tessera-idle` in `/usr/bin`, `/usr/libexec`, `/usr/local/bin`, plus the trusted sibling of the running `tessera` binary that the compositor spawns. Grants only `IdleInhibit` (ADR-0271) |

The `[ipc.scope_executables]` sub-table replaces the compiled-in allowlist
per scope: a scope named there admits exactly the listed paths — an empty
list refuses every claim — and a scope absent from the table keeps its
compiled-in defaults. Changes apply at the next connection handshake
through the ordinary live reload. Entries match literally or through
their own canonicalization, so a distribution symlink at either spelling
satisfies an entry.

```toml
[ipc.scope_executables]
atrium-portal = ["/opt/tessera/bin/xdg-desktop-portal-atrium"]
tessera-owner-admin = ["/usr/bin/tessera"]
```

## Key Bindings

Each `[[keybind]]` table binds a modifier set plus a key to an action.
Bindings layer over the [built-in defaults](#default-key-bindings): a file
with one binding keeps the rest. Several `[[keybind]]` tables may bind the
same action to different keys.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mods` | array of strings | `[]` | Modifier names, OR'd together. See [Modifier Names](#modifier-names). |
| `key` | string | required | Key name. See [Key Names](#key-names). |
| `action` | string | required | Action name. See [Action Names](#action-names). |

### Modifier Names

| Name | Aliases | Bit |
|------|---------|-----|
| `shift` | | Shift |
| `ctrl` | `control` | Control |
| `alt` | `mod1` | Mod1 (Alt) |
| `super` | `meta`, `win`, `mod4` | Mod4 (Super/Logo) |

Matching is exact on the depressed modifier mask: `mods = ["super"]` does
not also fire when Ctrl is held. Lock state (CapsLock, NumLock) does not
affect matching.

### Key Names

Letters (`a`–`z`, lowercased), digits (`0`–`9`), and the common controls:

| Name | Key |
|------|-----|
| `space` | Space |
| `return`, `enter` | Return / Enter |
| `escape`, `esc` | Escape |
| `tab` | Tab |
| `backspace`, `bs` | Backspace |
| `up`, `down`, `left`, `right` | Arrows |
| `home`, `end` | Home, End |
| `pageup`, `pgup`, `pagedown`, `pgdn` | Page Up / Down |
| `delete`, `del` | Delete |
| `print`, `prtsc`, `snapshot` | Print Screen |
| `f1` … `f12` | Function keys |

### Action Names

| Name | Aliases | Effect |
|------|---------|--------|
| `pivot` | `togglepivot`, `prism`, `toggleprism`, `spotlight`, `launcher`, `togglelauncher`, `apps` | Open or close the Pivot system intent surface (ADR-0151) |
| `skylight` | `toggleskylight`, `show_skylight` | Show or toggle Skylight |
| `vista` | `togglevista` | Open or close the Vista (window and workspace view) |
| `control_center` | `controlcenter` | Open or close the Control Center (quick controls, detail pages, tray) |
| `echo` | `toggleecho`, `toggle_echo`, `notifications` | Open or close Echo (notification history) |
| `close` | `closefocused` | Close the focused toplevel |
| `cycle` | `next` | Move focus to the next toplevel; while `Super` remains held, show the live preview strip |
| `prev` | `previous`, `cycleback` | Move focus to the previous toplevel; while `Super` remains held, show the live preview strip |
| `workspace_next` | `next_workspace`, `ws_next` | Switch to the next workspace |
| `workspace_prev` | `prev_workspace`, `ws_prev` | Switch to the previous workspace |
| `fullscreen` | `toggle_fullscreen`, `togglefullscreen` | Toggle the focused toplevel between fullscreen and its prior state |
| `always_on_top` | `alwaysontop`, `toggle_always_on_top`, `pin_window` | Keep the focused toplevel above ordinary windows, or release it |
| `aperture` | `screenshot`, `snapshot`, `prtsc` | Open Aperture (interactive screenshot region selector) |
| `ink` | `toggle_ink`, `toggleink`, `annotation`, `annotate`, `toggle_annotation` | Toggle Ink (screen annotation overlay) |
| `clear_ink` | `ink_clear`, `clear_annotation`, `annotation_clear` | Clear all strokes and notes from Ink |
| `destroy_ink` | `ink_destroy`, `close_ink`, `destroy_annotation`, `annotation_destroy`, `close_annotation` | Close and destroy Ink |
| `lock` | `lockscreen`, `lock_screen` | Secure the session with the first-party lock screen |
| `quit` | `exit` | Quit the compositor |

A matched binding is consumed before delivery to the focused client, so the
client never sees the key that triggered it.

### Default Key Bindings

These ship as built-in defaults and remain in effect when no override is
configured:

| Binding | Action |
|---------|--------|
| `Super+Tab` | `cycle` |
| `Super+Shift+Tab` | `prev` |
| `Super+Space` | `pivot` |
| `Super+O` | `vista` |
| `Super+S` | `control_center` |
| `Super+N` | `echo` |
| `Super+Q` | `close` |
| `Super+Right` | `workspace_next` |
| `Super+Left` | `workspace_prev` |
| `Super+F11` | `fullscreen` |
| `Super+Shift+T` | `always_on_top` |
| `Super+L` | `lock` |
| `Print` | `aperture` |
| `Super+Shift+A` | `ink` |
| `Super+Shift+Backspace` | `clear_ink` |
| `Super+Ctrl+Shift+A` | `destroy_ink` |
| `Super+Ctrl+Q` | `quit` |
| `Super+Shift+Return` | `quit` |

See [System Shortcuts](keyboard-shortcuts.md) for the complete default
keyboard and pointer shortcut reference.

## Accessibility

`[accessibility]` carries the visual, keyboard, and screen-reader assistance
policy (ADR-0166). Every field is opt-in: the defaults describe an unassisted
session.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `visual.zoom_factor` | number | `1.0` | Screen magnification. `1.0` is unmagnified; values below it are clamped up. |
| `visual.invert_colors` | boolean | `false` | Invert display luminance and colour channels. |
| `visual.high_contrast` | boolean | `false` | Strengthen contrast across window borders and text surfaces. |
| `visual.daltonism` | string | `none` | Daltonization correction mode. |
| `keyboard.sticky_keys` | boolean | `false` | Latch modifiers sequentially instead of requiring a concurrent chord. |
| `keyboard.slow_keys_ms` | integer | `0` | Reject presses shorter than this as involuntary tremors. `0` disables slow keys. |
| `keyboard.bounce_keys_ms` | integer | `0` | Reject a repeat of the same key inside this window. `0` disables bounce keys. |
| `screen_reader.enabled` | boolean | `false` | Export the shell's native UI hierarchy to `org.a11y.Bus`. |

```toml
[accessibility]
[accessibility.visual]
zoom_factor = 1.5
high_contrast = true
[accessibility.keyboard]
sticky_keys = true
slow_keys_ms = 200
[accessibility.screen_reader]
enabled = true
```

## Touchpad Gestures

Each `[[gesture]]` table binds a touchpad swipe — a finger count plus an
axis — to an action. Bindings layer over the
[built-in defaults](#default-gesture-bindings): a file with one binding
keeps the rest, and a binding for the same finger count and axis shadows
its built-in default.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `fingers` | integer | required | Finger count. Swipe gestures require at least 3 fingers. |
| `axis` | string | required | `horizontal` or `vertical`. |
| `action` | string | required | Gesture action name. See [Gesture Action Names](#gesture-action-names). |

A swipe whose finger count has any binding is compositor-owned and never
reaches client `zwp_pointer_gestures_v1` objects, even on an axis with no
binding. The gesture latches its axis once it travels 30 px, then fires
one step per 120 px of travel. Gestures do not run while the session is
locked.

### Gesture Action Names

Unlike key-binding actions, gesture actions are directional pairs: the
swipe's dominant direction selects the direction inside the action.

| Name | Aliases | Effect |
|------|---------|--------|
| `workspace_switch` | `workspaces`, `workspace` | Horizontal: swipe left switches to the next workspace, right to the previous one |
| `window_cycle` | `cycle_windows`, `windows`, `reel`, `switcher` | Vertical: swipe up or down to preview the next or previous window in Reel. End the gesture to focus it |
| `control_center` | `controlcenter` | Vertical: swipe down opens the Control Center, up closes it; fires once per gesture |
| `vista` | `window_vista`, `picker` | Vertical swipes move Vista with your fingers. Swipe up to open or down to close. Reversing before halfway or cancelling restores the initial state. |
| `none` | `unbind`, `disabled` | Consume the swipe without acting; shadows the built-in default on this axis |

### Default Gesture Bindings

These ship as built-in defaults and remain in effect when no override is
configured:

| Fingers | Axis | Action |
|---------|------|--------|
| 3 | horizontal | `workspace_switch` |
| 3 | vertical | `window_cycle` |
| 4 | vertical | `control_center` |

The four-finger vertical swipe opened Vista between ADR-0116 and
ADR-0119. Re-add that binding (shadowing the Control Center default) with:

```toml
[[gesture]]
fingers = 4
axis = "vertical"
action = "vista"
```

## Input Method

Configures the supervised Wayland input-method daemon launched over a
pre-authenticated `WAYLAND_SOCKET`
([ADR-0307](../adr/0307-supervised-wayland-input-method-capability-handoff.md)).
The compositor grants `zwp_input_method_manager_v2` and
`zwp_virtual_keyboard_manager_v1` exclusively to this supervised process while
keeping the public `WAYLAND_DISPLAY` socket fail-closed.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `enabled` | boolean | `true` | Enable or disable launching the supervised input-method daemon without clearing `command`. |
| `command` | array of strings | `[]` | Executable and arguments (`argv`) of the Wayland input-method daemon (for example `["typio"]`). An empty list disables launch. |

See [How to Configure a Wayland Input Method](../how-to/wayland-input-method.md)
for setup and verification.

## Example

```toml
schema_version = 2

[[keybind]]
mods = ["super"]
key = "space"
action = "launcher"

[[keybind]]
mods = ["super", "shift"]
key = "q"
action = "quit"

[[keybind]]
mods = ["super"]
key = "right"
action = "workspace_next"

# Move workspace switching from three fingers to four, and disable the
# built-in three-finger window cycle.
[[gesture]]
fingers = 4
axis = "horizontal"
action = "workspace_switch"

[[gesture]]
fingers = 3
axis = "vertical"
action = "none"
```
