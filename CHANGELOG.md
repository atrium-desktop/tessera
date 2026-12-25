# Changelog

Notable user-visible and contributor-visible changes to Tessera. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions
follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html) once the
project cuts a tagged release.

> **Project rename.** The project formerly known as **Aegis** was renamed to
> **Tessera**. Entries below this note use the new name; historical entries
> retain the original `Aegis`/`aegis` identifiers for accuracy. The GitHub
> repository moved from `atrium-desktop/aegis` to
> `atrium-desktop/tessera`. Environment variables use the `TESSERA_*` prefix
> (previously `AEGIS_*`). The bundled cursor theme uses the `Tessera` name.

## [Unreleased]

## [0.0.136] - 2026-12-26

### Changed
- Renamed Control Center to **Dial** across the shell, Settings, CLI, i18n
  catalogs, and documentation while preserving backwards compatibility for
  existing configuration files and Wayland wire opcodes
  ([ADR-0347](docs/adr/0347-rename-control-center-to-dial.md)).
- Simplified desktop wallpaper to image and video modes, retiring the
  `tessera-scene` 3D glTF runtime, multi-plane pointer parallax, and the
  parallax example assets
  ([ADR-0348](docs/adr/0348-image-and-video-only-wallpaper.md)).
- Modularized `tessera-shell` into a zero-feature chrome host and dedicated
  workspace crates (`tessera-shell-catalog`, `tessera-shell-a11y`,
  `tessera-shell-dial`, `tessera-shell-dock`, `tessera-shell-echo`,
  `tessera-shell-pivot`, `tessera-shell-skylight`, `tessera-shell-compositor`,
  and `tessera-shell-preview`) with standalone `<name>-preview` Cargo examples
  ([ADR-0349](docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

### Fixed
- Stabilized software-Vulkan and nested-compositor E2E tests and hardened CI
  workflow gates.

## [0.0.135] - 2026-12-25

### Changed
- Pin Optics 0.0.124 by commit. NV12 and P010 imports now carry explicit
  video matrix and range metadata in all builds. Failed GPU waits prevent
  premature buffer release and lock confirmation.
- Settings and shell panels now use wheel steps for mouse scrolling and
  preserve continuous touchpad motion in logical pixels.
- Control Center, the centered lock screen and Settings now use static photos
  with a built-in silhouette for accounts without a photo. Removed VRM and
  VRMA support, the 3D portrait editor and bundled model assets.

### Fixed
- Track pressed keys across keyboards on the same seat and clear stale key
  state when a device disconnects or focus changes.

## [0.0.134] - 2026-12-23

### Changed
- Streamlined workspace verification by moving panic discipline (`unwrap_used`,
  `expect_used`, `unimplemented`) to workspace Clippy lints
  ([ADR-0195](docs/adr/0195-panic-discipline-and-poison-recovery.md)),
  replacing custom `xtask` install-manifest checks with direct `Makefile`
  staging ([ADR-0311](docs/adr/0311-functional-data-tree-crate-owned-assets-and-declarative-destdir-install.md)),
  and retiring redundant `xtask` gates.
- Simplified `tessera-material` and `tessera-scene` build scripts to consume
  Optics header paths directly from `optics-gfx-sys`
  (`DEP_OPTICS_GFX_INCLUDE_PATHS`).
- Update the Optics libraries and Rust bindings to `v0.0.121`.

## [0.0.133] - 2026-12-23

### Added
- Unified Desktop Entry and Context contract (`tessera-protocol::entry`,
  protocol v51) providing a self-describing capability catalog
  (`ListEntries`), scope-filtered semantic snapshot (`GetDesktopContext`), and
  authority-checked invocation (`InvokeEntry`) shared across UI, CLI, MCP, and
  Nora ([ADR-0340](docs/adr/0340-unified-desktop-entry-and-context-contract.md)).
- First-party out-of-process AI desktop steward **Nora** (`tessera-nora`) with
  deterministic local intent planning, OpenAI-compatible tool-calling support,
  declarative policy precedence, risk-gated confirmation, and `tessera nora`
  CLI integration ([ADR-0341](docs/adr/0341-nora-first-party-desktop-steward.md)).
- Instant `NETLINK_KOBJECT_UEVENT` wakeups for `/sys/class/power_supply`
  changes, paired with Skylight power-connected/disconnected OSDs and audio
  cues.

### Changed
- Routed `tessera-shell-client`, `tessera-settings`, `tessera-control`
  (`tessera entry list|context|call`), `tessera-mcp`, and Pivot launcher
  desktop actions through the Unified Desktop Entry catalog.
- Protocol 51 adds unified entry and desktop context RPCs; update first-party
  components together.

## [0.0.132] - 2026-12-23

### Added
- Out-of-process Bluetooth service (`tessera-bluetoothd`, `tessera-bluetooth`,
  and `tessera-bluetooth-system`) isolating BlueZ system D-Bus access behind a
  per-user Unix-socket protocol ([ADR-0339](docs/adr/0339-out-of-process-bluetooth-service.md)).

### Changed
- Renamed the window switcher to **Reel** (preview with `TESSERA_PREVIEW=reel`;
  the previous `switcher` name still works for previews and gestures), and
  aligned shell chrome naming for **Echo** (notifications), **Aperture**
  (screenshot), and **Ink** (annotation).
- Expanded Control Center Wi-Fi, Bluetooth, Cast, Audio, and detail/scan views
  with refreshed icons, theming, and localized copy.
- Refined single-surface, overlay, underlay, and scanout presentation planning
  and added `tessera-mcp` to default workspace members.
- Update the Optics libraries and Rust bindings to `v0.0.120`.

## [0.0.131] - 2026-12-23

### Changed
- Make Miracast an opt-in compile-time module behind the `miracast` Cargo
  feature and exclude `tessera-cast` and `tessera-cast-capture` from default
  builds, session launchers, and default `make install` staging
  ([ADR-0338](docs/adr/0338-optional-miracast-module.md)). Default builds hide
  the Cast quick-toggle tile in Control Center and omit the Cast settings page
  unless casting is compiled in or active.
- Refine Pivot launcher rendering, motion, and localized action/kind labels,
  and reorganize the Control Center Sound detail view with playback and input
  faders and scroll gutters.
- Replace runtime panic paths in `PresentationScheduler` with an owned
  `RenderTransaction` typestate token and simplify non-blocking
  `linux-drm-syncobj-v1` fence export and Wayland pointer/routing paths.
- Update the Optics libraries and Rust bindings to `v0.0.119`.

## [0.0.130] - 2026-12-22

### Added
- Named [power profiles](docs/reference/config.md#idle-and-locking) with separate
  battery and AC deadlines and a lock-relative display blanking timer
  ([ADR-0336](docs/adr/0336-power-profiles.md)). Manage profiles in
  `tessera-settings power` and switch the active profile from Control Center or
  `tessera system power-profile <name>`.
- Previous-session failure diagnosis with `tessera doctor --previous` and
  external pressure recording with `tessera doctor --record`
  ([ADR-0337](docs/adr/0337-previous-session.md)).
- Dedicated Wallpaper module and preview panel in `tessera-settings`.

### Changed
- Update the Optics libraries and Rust bindings to `v0.0.117` and compile
  `tessera-material` and `tessera-scene` Slang shaders directly to validated
  Vulkan 1.3 SPIR-V.
- Protocol 50 updates the power settings schema and replaces fixed power modes
  with named profiles. Update first-party components together.

## [0.0.129] - 2026-12-20

### Added
- Preview [color themes](docs/reference/config.md#color-themes) in Settings
  and reload custom palettes from disk. `tessera config validate` checks
  referenced theme files offline.
- Wi-Fi and Bluetooth link sounds follow the notification sound preference.

### Changed
- Update the Optics libraries and Rust bindings to `v0.0.115`.

### Fixed
- Wait for the application icon scanner at shutdown so SVG rendering finishes
  before native libraries unload.
- Apply configuration edits made during compositor startup on the first
  worker probe. Preserve inline window decoration policy when saving
  appearance preferences.

## [0.0.128] - 2026-12-20

### Changed
- Desktop Miracast adapts capture cadence and VA-API budgets for both
  DMA-BUF and SHM. IPC 49 supports in-place pacing with Atrium. Update
  the caster and capture helper together. A failed desktop request now
  reports the error and stops. Use `--source pattern` to send color bars.

### Fixed
- Headless and nested monitor capture selects shared memory when the host
  cannot export a presented frame, avoiding a first-frame timeout.
  Casting and recording offer DMA-BUF and shared memory together so a
  shared-memory producer can accept the first PipeWire link.

### Removed
- Direct iwd support for station networking and Miracast. Choose `auto`,
  `kestrel` or `networkmanager` under `[network]`. Update the compositor
  and `tessera-networkd` together for network protocol version 2.

## [0.0.127] - 2026-12-19

### Added
- Choose a default Miracast video priority, resolution, frame rate and peak
  bitrate in `tessera-settings cast`. Save separate preferences for each
  receiver. Changes take effect on the next connection.

### Changed
- Negotiate video modes against the receiver’s current capabilities. If a
  saved mode is unavailable, the sender follows the selected priority.
  Automatic bitrate uses previous sessions with that receiver to adjust the
  next stream ([ADR-0330](docs/adr/0330-miracast-video-policy.md)).
- The new `SetCastVideo` action requires IPC protocol 48 and display settings
  write access. Update the compositor and `tessera-castd` together for cast
  daemon protocol 2.

## [0.0.126] - 2026-12-19

### Added
- Program KMS `COLOR_ENCODING` / `COLOR_RANGE` from `wp_color_representation`
  commitments (`yuv_color`) on direct-scanout, overlay, and underlay planes for
  YUV dma-bufs ([ADR-0275](docs/adr/0275-yuv-overlay-offload-requires-a-sampleable-composition-fallback.md),
  [ADR-0277](docs/adr/0277-subsurface-video-underlay-with-primary-hole-punching.md)),
  failing closed to composition for untagged YUV buffers and reusing
  primary-plane scanout formats for multi-GPU secondary outputs.
- Add cumulative plane bypass rejection telemetry (`PlaneRejectionStats`) to
  `FrameStatsSnapshot`, reported by `tessera-control` frame-stats output.

### Changed
- Decompose the compositor runtime and IPC dispatch into per-concern modules:
  `tessera-ipc` dispatch into authority, capture_stream, commands, handshake,
  interaction, and queries files; compositor runtime into bootstrap, input
  (capture_queue, cursor, events, synthetic), iteration (actions, capture,
  domains, probes), output_target_render (group_pass, union_present), and
  presentation (bypass, cursor_plane, single_surface) files.
- Harden capture crop and picked-pixel arithmetic with checked integer math and
  per-output damage invalidation, and refresh crate READMEs and documentation.
- Confirm Optics pins remain at the latest published `v0.0.114` release
  (`219701c2d4eba4`) and regenerate the canonical `Cargo.lock`.

## [0.0.125] - 2026-12-19

### Added
- Add the `tessera-cast-capture` zero-copy PipeWire DMA-BUF to VA-API capture
  helper crate (with install manifest, CI system dependencies,
  `xtask/dependency-policy.toml`, `xtask/panic-baseline.toml`, and build
  script wiring) for live casting and `record`, falling back transparently to
  `gst-launch-1.0` + `ffmpeg h264_vaapi` SHM capture when unavailable.
- Add `--profile redmi-a75` and media-plane verification flags (`--duration`,
  `--max-packets`, `--dump-ts`, `--expect-audio`) to `tessera-cast sink`,
  modeling observed Stagefright/Android 10 quirks and verifying received
  MPEG-2 TS and AAC ADTS frames.
- Add `serve` alias for `tessera-cast cast` and `--no-radio` for loopback or
  pre-established network testing.

### Changed
- Mark the `tessera-cast` spawner thread at normal priority (`mark_session_spawner`)
  instead of background priority to avoid starving media capture/encoding, and
  log shell chrome render errors in compositor presentation.
- Remove the obsolete `crates/tessera-cast/examples/mux_ref.rs` example, update
  `typos.toml` for C `spa_buffer` fields, refine crate/module docstrings, and
  sync architecture, setup, reference, and Miracast runbook documentation.
- Confirm Optics pins remain at the latest published `v0.0.114` release
  (`219701c2d4eba4`) and regenerate the canonical `Cargo.lock`.

## [0.0.124] - 2026-12-19

### Added
- Native zero-overhead-when-off Flight Recorder (`tessera-telemetry`), protocol
  47 IPC leases (`FlightRecorderStart`, `FlightRecorderSnapshot`,
  `FlightRecorderStop`), native Rust root-cause analyzers, and intent-first
  live diagnostics commands (`tessera doctor` and
  `tessera diagnose [stutter|direct-scanout|pacing|full]`) without restarting
  the session ([ADR-0329](docs/adr/0329-native-flight-recorder-and-intent-first-diagnostics.md)).
- Always-on `retry_frames` and `max_retry_streak` counters in
  `FrameStatsSnapshot` (`tessera system frame-stats` and `tessera doctor`) so
  untracked backend retry storms are immediately visible.

### Changed
- Split the `tessera-cast` Miracast WFD RTSP initiator exchange into explicit
  M3 (`GET_PARAMETER` capability query), M4 (`SET_PARAMETER` source
  parameters), and M5 (`SET_PARAMETER` `SETUP` trigger) phases, add
  self-contained synthetic AAC audio for `--source pattern --audio`, and expand
  `tessera-cast` media/session diagnostics and documentation.
- Refine `ConfirmPrompt` spacing and layout in `tessera-shell`, drop unused
  window-switcher/Wayland helpers, reduce the `tessera-platform` and
  `tessera-wayland` panic baselines, and update `xtask/dependency-policy.toml`
  and CI for `tessera-telemetry`.
- Verify Optics pins against the latest published `v0.0.114` release and
  regenerate the canonical `Cargo.lock`.

## [0.0.123] - 2026-12-18

### Added
- Protocol 46 adds explicit ScreenCast persistence opt-in (`remember_label` and
  `ConfirmPickResult::ConfirmedAndRemember`) to `Request::PickConfirm`, with
  confirm-prompt UI support and a new **Privacy** module in `tessera-settings`
  for auditing and revoking remembered ScreenCast grants
  ([ADR-0328](docs/adr/0328-tiered-screencast-persistence-and-revocation.md)).

### Changed
- Center the privacy indicator on Skylight's Hot Zone mount as its non-collapsed
  resting state, morph Skylight out of the capsule with a dedicated slot while
  preserving `ChromeLayer::Privacy` isolation, formalize component-owned
  position-aware motion, and remove redundant second-row battery text captions
  in Skylight ([ADR-0327](docs/adr/0327-component-owned-motion-and-skylight-privacy-fusion.md)).
- Refactor Control Center Wi-Fi, Bluetooth, Audio, and Cast subpages onto a
  shared detail-page presentation with expandable Wi-Fi and Bluetooth device
  rows.
- Split `tessera-dbus` transport into dedicated reader and writer halves and
  streamline BlueZ, NetworkManager, and StatusNotifierWatcher clients.
- Remove unused dev-dependencies (`tempfile` in `tessera-control` and
  `tessera-network`, `tessera-test-support` in `tessera-wayland`), update
  `xtask/dependency-policy.toml`, refresh documentation, and regenerate the
  canonical `Cargo.lock` against Optics `v0.0.114`.

### Fixed
- Add bounded exponential backoff (`1 ms` up to one refresh interval) for
  consecutive untracked backend `EBUSY` retries in `PresentationScheduler` so
  transient post-flip rejections recover within the same vblank without
  degrading into a wakeup storm.

## [0.0.122] - 2026-12-18

### Added
- Protocol 45 adds offscreen workspace streaming (`StreamTarget::Workspace`)
  and three-tier interactive ScreenCast target picking (`Window`, `Workspace`,
  `Output`) directly inside Vista instead of freezing the desktop in the
  screenshot overlay.

### Changed
- Rename Overview to **Vista** and Glance HUD to **Skylight** across shell
  chrome, layout, protocol/IPC, CLI, MCP, hot zones, Settings, localization
  catalogs, developer scripts, tests, and documentation.
- Align the workspace Optics dependencies with the latest published `v0.0.114`
  release and regenerate the canonical `Cargo.lock`.

### Fixed
- Avoid wrapping the Control Center main body in a scroll container when its
  sections fit within the available height, and track remaining body height
  accurately when the session strip is open.

## [0.0.121] - 2026-12-18

### Fixed
- Replace single-slot latest-wins staged DMA-BUF handling with a two-slot
  advancing-front plus latest-wins-back queue, transfer unsignaled acquire
  fences on superseded `syncobj_release`, reject unsignaled client acquire
  fences on direct KMS scanout paths, emit minimal `FB_ID`-only
  `PAGE_FLIP_ASYNC` commits with cached per-output permanent rejection, diff
  sticky connector/CRTC properties, and map non-modeset overlay-transition
  failures to scanout fallback ([ADR-0325](docs/adr/0325-two-slot-staged-dmabuf-and-minimal-atomic-async-scanout.md)).

### Changed
- Replace discrete Hot Zone slots with a unified edge/corner placement model,
  add direct-manipulation perimeter dragging and Overview event previews in
  Settings, preview Click/Hover and secondary actions, and remove legacy
  `slot`/`position` configuration keys ([ADR-0326](docs/adr/0326-flexible-hot-zone-placement-and-overview-preview.md)).
- Update Glance HUD, privacy indicator, notification, sheet, and Settings
  placement to consume the shared hot-zone geometry resolver and localization
  catalog.
- Align the workspace Optics dependencies with the latest published `v0.0.113`
  release and regenerate the canonical `Cargo.lock`.

## [0.0.120] - 2026-12-18

### Fixed
- Replace exported `CRTC OUT_FENCE_PTR` (`drm_crtc_fence`) handles with
  page-flip receipts (`FlipReceipt`) and fail-safe lost-flip recovery, commit
  mode-sized direct scanout with NULL `FB_DAMAGE_CLIPS` to avoid PSR2 Selective
  Fetch failures, and split event-loop dispatch vs. prepare watchdog timings
  ([ADR-0324](docs/adr/0324-page-flip-receipts-over-crtc-out-fences-and-direct-scanout-geometry.md)).
- Use optional `-auth` and `-session` prefixes for `pam_sigil.so` in
  `data/pam/tessera-lock` so missing optional PAM modules never emit errors.

### Changed
- Update the pinned Optics libraries and Rust bindings to `v0.0.113`, share
  Optics `gfx` header discovery across `tessera-material` and `tessera-scene`,
  and update shell widgets for Optics `v0.0.113` APIs.
- Lower the production panic baseline from 83 to 16 sites across the compositor,
  Wayland, platform, IPC, MCP, D-Bus, cast, image, config, and control crates.
- Expand Kestrel network/cast D-Bus integration (hotspot, session, and default
  device support) and streamline D-Bus client helpers across NetworkManager,
  iwd, Kestrel, and BlueZ.
- Align CLI, configuration, session-service, setup, and architecture
  documentation with current features and prune retired device design assets.

## [0.0.119] - 2026-12-17

### Developer workflow
- Preserve custom Git hook paths during setup and reject non-regular Cargo override files.
- Use `scripts/dev.py setup` to initialize a worktree and `doctor` to validate its locked Optics graph. Session launches no longer refresh the lockfile.
- Add CI compilation gates for optional `dbus-system` and `tessera-shell --all-features` builds.

### Added
- Settings → Sound edits theme, effect volume and event categories. Workspace
  slide sounds are opt-in. Protocol 44 introduces scoped sound preference
  edits ([ADR-0320](docs/adr/0320-workspace-sound-timing-and-settings.md)).
- Volume changes and low battery warnings have short sound cues. The
  [sounds configuration](docs/reference/config.md#system-sounds) controls
  gain, Classic and Soft themes, and optional notification and screenshot sounds.
  Builds now require
  PipeWire development headers. See [ADR-0318](docs/adr/0318-semantic-session-feedback-and-native-playback.md).
- Promote overview layout lifetime, retained SHM snapshot storage, hardware
  sRGB upload paths for opaque untagged SHM buffers, and GPU/upload timing
  observability ([ADR-0321](docs/adr/0321-screen-relative-overview-placement.md),
  [ADR-0322](docs/adr/0322-overview-layout-lifetime.md),
  [ADR-0323](docs/adr/0323-shm-snapshot-storage.md)).

### Changed
- Update the pinned Optics libraries and Rust bindings to `v0.0.112`.
- Remove superseded in-process shell chrome intent drains left over from the
  ADR-0297 `tessera-shell` split, eliminate unread `xdg_toplevel_icon_v1`
  buffer copies, and lower the production panic baseline from 139 to 83 sites
  (including NUL-safe Wayland MIME offers).
- Converge architecture, setup, roadmap, and crate documentation with the
  current workspace topology and prune completed migration handoffs.

## [0.0.118] - 2026-12-15

### Changed
- Update the pinned Optics libraries and Rust bindings to `v0.0.110`.
- Harden D-Bus wire validation (`tessera-dbus`) to reject invalid object-path
  characters and non-boolean (`0`/`1`) wire boolean values, and expand unit
  coverage for D-Bus wire encoding, audit ring sequence invariants, and bounded
  image/GIF decoding.
- Isolate Wayland and D-Bus unit, integration, and E2E tests onto listener-free
  servers and private `dbus-daemon` buses without silent skips, and set
  `retries = 0` for the CI nextest profile.

## [0.0.117] - 2026-12-15

### Changed
- Update the pinned Optics libraries and Rust bindings to `v0.0.108`.
- **One floating status surface: the Glance HUD absorbs the system OSD
  (ADR-0312).** The HUD appears where its Hot Zone is mounted (top centre by
  default) and follows it to any edge or corner. A change shows a *moment* for
  about two seconds: volume, brightness, a wireless or Bluetooth link, the
  audio output, a `[battery] warn_at` threshold, or the workspace changing on
  the HUD's screen. Clicking the Hot Zone, or tapping `Super` twice, opens a
  *card* with the time and date, workspace dots, icons for readings that are
  not normal, and a battery gauge that says what its level means in time
  ("2 h 15 min left", "Full in 40 min"). The `glance-hud` Hot Zone's default
  trigger is now `click`, so passing the pointer along the edge no longer
  raises it. Clicking the card opens the Control Center. Readings no longer
  appear above the Dock.
- **Always-on privacy indicator (ADR-0313).** While the screen is recorded or
  cast, or an application uses the microphone, a small capsule beside the
  Glance HUD shows a red (screen) or orange (microphone) dot for as long as
  the capture lasts. It stays over fullscreen windows, prompts, the window
  switcher and the screenshot freeze, cannot be dismissed, and is part of
  captured frames. While it is visible a fullscreen client is composited
  instead of scanned out directly. This restores ADR-0128's recording
  indicator, which no surface had drawn.
- **The battery reading covers every battery and its time is steady
  (ADR-0312).** Machines with two packs report the whole charge,
  energy-weighted, and batteries are recognized by type rather than a `BAT*`
  name, so peripheral batteries never count. The time estimate is smoothed and
  reads "Calculating…" for half a minute after you plug in or unplug.
- The Glance card stays open until you click outside it, click its Hot Zone or
  tap `Super` twice, and closes when Pivot, a sheet, the Overview or a prompt
  takes over; a reading that arrives meanwhile appears inside it. The
  workspace moment reports the HUD's own screen, whatever switched it.
- **Fixed:** transient readings outlived their two seconds after an idle gap,
  because their lifetime summed frame deltas the shell clamps to 0.1 s. Their
  timers now read the monotonic clock.
- `tessera system status` prints the battery's time to empty or full, or
  "estimating".
- The Control Center's battery label adds the time left or the time to full.
- **Breaking (protocol):** `tessera_shell_v1` is version 5: `present` gains the
  `glance` surface and `show_glance` is retired (never sent; its opcode is
  kept). The shell binds version 5 only.
- **Breaking (packagers): `system/` is now functional `data/` driven by
  `data/manifest.toml` and `DESTDIR`-only staging (ADR-0311).** Installable
  non-binary files now live under `data/` (`data/bin/`, `data/systemd/`,
  `data/pam/`, `data/applications/`, `data/icons/`), `tessera.service` is
  parameterized as `data/systemd/user/tessera.service.in` (`ExecStart=@bindir@/tessera`),
  and distribution packages can stage full or per-component builds (`core`,
  `agent`, `casting`) via `make install DESTDIR="$pkgdir" PREFIX=/usr SYSCONFDIR=/etc`
  or `cargo run --locked -p xtask -- install --destdir ...`. `xtask check-install-manifest`
  now enforces the entire binary + `data/` + template + documentation contract in
  one gate (replacing `check-system-files`).
- Relocated embedded binary assets from the retired root `assets/` directory to
  their owning crates (`crates/tessera-assets/assets/cursors/`,
  `crates/tessera-shell/assets/icons/`, `crates/tessera-wallpaper/assets/`,
  `crates/tessera-avatar/assets/debug/`) and moved example/test wallpapers to
  `docs/examples/parallax-wallpaper/layers/` and `tests/fixtures/wallpapers/`
  (ADR-0311).

## [0.0.116] - 2026-12-13

### Added
- Pivot supports text editing, clipboard operations and input methods.
  Control Center shows media artwork and updated battery information.
- Performance reports retain virtual deadlines, physical DRM flips and
  injected stalls. Local history supports offline review and regression
  bisection across compatible Git revisions.
- `cargo xtask test` runs the core and private Wayland tests locally
  and in CI. Separate plans cover native composition, offscreen timing,
  live nested or DRM output and optional browser compatibility.
- Composition diagnostics link surface damage to the original acquired
  image. A pair of in-tree Wayland clients drives private regression tests
  and live trials. Chrome and Foot remain available for media checks.

### Fixed
- Replacing a single ordinary window in one dispatch repaints the old and
  new decorated bounds without forcing a full redraw of every output buffer.
- Frame stats distinguish matching DRM client IDs on different PCI devices
  and omit Render rates across client replacement or counter reset.

### Changed
- Update the pinned Optics libraries and Rust bindings to `v0.0.107`.
- The session launchers are now `run-nested-session.sh`, `run-drm-session.sh`
  and `use-systemd-session.sh`. They replace `run-nested-dev.sh`,
  `run-drm-dev.sh` and `use-dev-session.sh`, respectively.
- Nested and DRM sessions isolate configuration, data and IPC by checkout,
  binary directory and instance. Use `--print-ipc` to locate a socket.
  Run `--build-only` once before using `--no-build` to record the matching
  sources and executables. The launchers reject stale or mixed builds.
- Use `scripts/with-optics.sh` to run Cargo checks and tests with the same
  Optics environment as session builds.
- DRM, nested and systemd development sessions now build the locked Optics
  release in a private cache and link it statically by default. Worktrees
  with the local Cargo patch keep dynamic linking and `release-fast`.

## [0.0.115] - 2026-12-12

### Added
- **Computer-use qualification** includes private Wayland probes for a Qt
  editor and Chrome, opt-in MCP timing records and paired DRM checks for
  physical frame pacing during slow capture delivery.
- **Settings → Hot Zones** (ADR-0308). Assign click, right-click and hover
  actions around the display. Positions adapt to the logical edge length.
  Saving bindings requires protocol 39 and `WriteSettingsHotZones`.

### Changed
- **Shell panel version 4** preserves the original request numbers and
  adds shaped backdrops and a notification history command. Earlier panels
  use rounded rectangles. The retired live preview request has no effect.
- **Computer use requires native IPC 40** (ADR-0309). Upgrade the MCP
  bridge and compositor together. Preview each group and pass its reviewed
  revision and members on transfer. Retain the compositor lifetime string
  alongside the action ID for recovery. Direct text rejects sensitive
  fields and accepts at most 4,000 UTF-8 bytes per commit.
- **Control Center and Notifications** share the last top-edge position
  and the top-right corner. Left-click for compact controls and right-click
  for history. Notification banners follow the history panel's placement
  and motion. The idle selector explains each mode alongside battery status.

### Fixed
- **Dock and application launcher empty when `tessera-shell` has `cap_sys_nice+ep` (ADR-0305).**
  Executing a file-capability binary clears the process's dumpable flag, so the
  compositor could not read the shell's `/proc/<pid>/exe`. It refused the
  executable-bound `tessera-shell` IPC scope, and the shell ran without its
  application catalog. `tessera_env::capabilities::drop_all` now restores
  `PR_SET_DUMPABLE=1` once every capability set is verified empty.

## [0.0.114] - 2026-12-11

### Added
- **Init-and-drop process capabilities (`tessera-env::capabilities`, ADR-0305).**
  Added direct Linux v3 `capget(2)`/`capset(2)` and ambient-capability clearing
  primitives with zero external dependencies. `tessera` and `tessera-shell` now
  drop all Effective, Permitted, Inheritable, and Ambient capabilities
  fail-closed immediately after Vulkan device creation and frame-thread
  scheduling elevation (and before spawning workers, publishing sockets, or
  forking children); one-shot `tessera` CLI invocations drop capabilities before
  logging or IPC.
- **Full cgroup v2 `MemoryLow=256M` ancestor propagation and `session.slice` `CPUWeight=1000` (ADR-0305, ADR-0306).**
  Added vendor systemd drop-ins for `user.slice.d/50-tessera-compositor-memory.conf`,
  `user-.slice.d/50-tessera-compositor-memory.conf`, and
  `session.slice.d/50-tessera-compositor.conf` (`CPUWeight=1000` +
  `MemoryLow=256M`), backed by startup ancestor-chain diagnostics in
  `tessera`'s scheduling delegation checks and mechanical integration tests.
- **Declarative `graphical-session.target` teardown on `tessera.service` (ADR-0306).**
  Wired `PropagatesStopTo=graphical-session.target`,
  `OnSuccess=tessera-shutdown.target`, `OnFailure=tessera-shutdown.target`, and
  `ExecStopPost` session-environment cleanup directly into `tessera.service` so
  clean exits and direct `systemctl --user start tessera.service` runs tear down
  the graphical session cleanly.

### Changed
- **Minimal realtime scheduling scope and deferred watchdog arming (ADR-0305).**
  Restricted realtime scheduling strictly to `ThreadRole::Frame` using bounded
  `SCHED_RR | SCHED_RESET_ON_FORK` (removing `SchedPolicy::Fifo`), moved
  `ThreadRole::FrameFeeder` (`CaptureWorker`, `WallpaperLoader`) to
  `SCHED_OTHER` at `nice -5`, prevented `tessera-ipc` accept/connection/writer
  threads from inheriting realtime scheduling or frame-CPU pinning, and moved
  `RLIMIT_RTTIME`/`SIGXCPU` watchdog arming to `run_loop` entry after one-time
  startup initialization.
- **Bounded session RLIMITs and removal of no-op `IOWeight` (ADR-0306).**
  Bounded `LimitMEMLOCK` from `infinity` to `512M` and added session-wide
  `LimitRTTIME=2000000` (2 s ceiling) across `user@.service.d` and
  `tessera.service`, removed decorative `IOWeight=1000` from `tessera.service`,
  and updated startup delegation checks and documentation accordingly.
- **Optics pin confirmed at latest published release `v0.0.106`.** All Optics
  workspace dependencies remain pinned to `v0.0.106` (the latest published
  remote tag).

### Fixed
- **Ordinary desktop launches no longer inherit `tessera.service`'s `UMask=0077` (ADR-0306).**
  `tessera-launch-services` now restores POSIX `umask(0o022)` inside `pre_exec`
  for ordinary user application launches while keeping `UMask=0077` on the
  compositor, supervised session daemons, and Interaction Domain sandboxes.

## [0.0.113] - 2026-12-11

### Added
- **Computer-use contract and IPC protocol 38 (ADR-0299, ADR-0300, ADR-0301).**
  Added delegating interaction groups, scene-bound image-pixel input
  validation, reserved action lookup keys with recoverable dispatch receipts,
  and bounded observable-effect waits across `tessera-authority`,
  `tessera-wayland`, `tessera-protocol`, `tessera-ipc`, `tessera`, and
  `tessera-mcp` (`COMPUTER_USE_MIN_PROTOCOL_VERSION = 38`).
- **End-to-end high-priority presentation and slow-client isolation (ADR-0302).**
  Added observable GPU preemption diagnostics (`CAP_SYS_NICE` startup check),
  bounded `RLIMIT_RTTIME` realtime CPU watchdog with async-signal-safe
  `SIGXCPU` demotion, elevated shell UI presentation pacing, opt-in GPU/CPU
  frame timing traces, and non-blocking slow-client isolation.
- **Wayland global version parity and child resource inheritance (ADR-0303).**
  Enforced exact protocol global version parity and child resource version
  inheritance across `tessera-wayland`, backed by automated version-parity
  tests and `xtask check-vtables`.
- **Window pacing verification harness.** Added reference and Optics window
  pacing end-to-end tests and trace analysis scripts (`scripts/*window-pace*`,
  CI jobs) for presentation feedback and frame-delivery verification.
- **Non-sudo live-session development override (`scripts/use-dev-session.sh`).**
  Added a pure user-level systemd drop-in helper (`--status`, `--revert`,
  `--runtime`, `--profile`) for testing workspace builds inside a real user
  session without touching `/usr` or using `sudo`, with `CARGO_TARGET_DIR`
  support, `ExecStart` escaping, persistent-over-runtime status reporting, and
  build-tree sibling `tessera-settings` admission under `LOCAL_SETTINGS_SCOPE`.

### Changed
- **Optics v0.0.106 and safe Rust UI/graphics API adoption.** Pinned all Optics
  workspace dependencies (`optics-gfx`, `optics-gfx-sys`, `optics-ui`,
  `optics-ui-sys`, `optics-build`) to `v0.0.106`. Migrated `tessera-design`,
  `tessera-settings`, `tessera-shell`, `tessera-shell-client`, `tessera-lock`,
  `tessera-composite`, and `tessera-material` to safe Optics v0.0.106 builders
  and helpers (`VectorIcon`/`IconPath`, typed `IconId`, `PopupMenu`, `field`,
  `switch`, `slider`, `ComboBox`, `CanvasCommands::draw_image_with`,
  `Error::check_raw`, and `optics_gfx_bindless_sample_level`), retiring the
  local `tessera-composite::image_draw` and `tessera-shell::widgets::icons`
  shims and removing unused fallback icon assets (`unknown.png`,
  `Glyph::FileText`, `generic_icon_surface`).
- **Fail-closed `Request::Subscribe` and per-event lane filtering (ADR-0304).**
  `Request::Subscribe` now requires `query` and a live scope pregranting at
  least one coarse `Observe*` capability; every coarse and journal
  subscription lane filters broadcasts against its live scope (built-in
  scopes and agent principals alike).

### Removed
- **Removed `scripts/install.sh` and `docs/dev/packaging.md`.** Consolidated
  the install manifest into `docs/how-to/build-and-run.md` (with `xtask
  check-install-manifest` and `xtask check-system-files` validating it
  directly); host installation belongs to distribution packages, while live
  developer session testing uses `scripts/use-dev-session.sh`.
- **Removed deprecated `[dock]` autohide keys (`autohide`,
  `autohide_timeout`, `autohide_dwell`).** Existing v1/v2 configs containing
  these keys are rejected on load under `deny_unknown_fields`; run
  `tessera config migrate` before upgrading to strip them automatically.

### Fixed
- **Fail-closed authorization reaches every first-party client (ADR-0304).**
  Anonymous IPC connections observe nothing, so the `tessera` CLI's query
  commands, Settings, the shell's watch link, the idle daemon, and
  `xdg-desktop-portal-atrium`'s settings links claim their built-in scopes on
  every connection. `tessera-idle` can power the displays off and on again:
  its anonymous request had been refused every five seconds. Commands,
  settings transactions and agent-policy writes check the connection's
  capability class again, as well as its scope. The admin scopes also admit
  the compositor's own executable, so a build-tree compositor accepts that
  build's CLI. Built-in scopes have one definition
  (`ActorScope::owner_admin` and siblings), used by the compositor and by
  every test fake.
- **The Print-key screenshot is journaled again** as
  `JournalMutation::Screenshot`, now that screenshots are no longer an IPC
  command.
- **Atomic JSON log emission, isolated Wayland e2e tests, and panic hygiene.**
  `tessera-env` now formats and writes each newline-delimited JSON log record
  in a single `write_all` call, `tessera-wayland`'s clipboard and drag e2e
  suites bind each test server inside an isolated temporary runtime directory
  so parallel test processes never collide on shared `XDG_RUNTIME_DIR` sockets,
  and redundant panic sites in `tessera-ipc` dispatch and `tessera-idle` were
  removed (lowering `xtask/panic-baseline.toml`).
- **Updated locked `serde` crates** off yanked `1.0.229` to `1.0.230`.

## [0.0.112] - 2026-12-08

### Added
- **Workspace-global window sync and Dock interactive-bounds architecture (ADR-0298).**
  Added IPC `Request::GetAllWindows` (reusing `Response::Windows`) and expanded
  `Event::WindowsChanged` to fire on both visible-workspace and global toplevel
  changes so `tessera-shell` keeps `Shell::set_windows` and
  `Shell::set_all_windows` synchronized in lockstep.
- **Overview keyboard navigation and Show-Desktop corner transitions.**
  Added keyboard navigation and spatial emphasis animation to the window
  overview, analytic springs (`AnalyticSpring`) and `ease_out_quint` easing in
  `tessera-desktop`, and corner-peek Show-Desktop window transitions.

### Changed
- **Optics v0.0.104.** Pinned all Optics workspace dependencies (`optics-gfx`,
  `optics-gfx-sys`, `optics-ui`, `optics-ui-sys`, `optics-build`) to `v0.0.104`,
  adopting analytic shadows, motion presets, and `draw_with` material effects in
  `tessera-composite` and `tessera-material`.
- **Dock hover stability and Wayland stationary-pointer re-hit (ADR-0298).**
  Unified Dock pointer capture, Wayland `input_region`, autohide keep-alive, and
  tile hit-testing around `Dock::live_interactive_bounds`, stopped treating
  out-of-display pointer-leave sentinels as directional retreat, and updated
  `tessera-wayland` to re-evaluate stationary pointer focus when a mapped
  surface commits a changed `input_region`.
- **Toast and subsurface presentation polish.** Added entrance/exit opacity
  animation and damage/animation tracking to notification toasts, and refined
  subsurface output clipping and render opacity in `tessera-wayland`.

## [0.0.111] - 2026-12-08

### Added
- **Frame-thread scheduling and flip-window telemetry.** `HostMetricsSnapshot`
  now reports the compositor frame thread's scheduling policy, realtime
  priority, nice value, and runqueue wait (`frame_thread`), and the IPC
  protocol exports per-output flip samples (`OutputFlipSample`) and window
  summaries (`FlipWindowStats`).
- **Automated isolated-VT DRM verification guide.** Added
  `docs/dev/guides/verification/automated-isolated-vt-drm.md` documenting how to run
  bare-metal KMS verification on a separate TTY without disturbing an active
  desktop session.

### Changed
- **Optics v0.0.103.** Pinned all Optics workspace dependencies (`optics-gfx`,
  `optics-gfx-sys`, `optics-ui`, `optics-ui-sys`, `optics-build`) to `v0.0.103`
  and removed direct `-sys` dependencies from higher-level crates in favor of
  the safe `optics-gfx` and `optics-ui` crates.
- **Compositor resource protection and lock-screen responsiveness.**
  `tessera.service` now configures `CPUWeight=1000`, `IOWeight=1000`,
  `MemoryLow=256M`, and `ManagedOOMPreference=omit` to protect the compositor
  and supervised shell under CPU, I/O, and memory pressure; `tessera-lock`
  applies best-effort `nice -5` elevation for interactive unlock responsiveness.
- **Host system action serialization and DRM multi-GPU hardening.** Serialized
  host service mutations on a dedicated FIFO lane in the runtime, expanded
  multi-GPU DRM and plane-commit handling, and decomposed large runtime,
  Wayland, DRM, composite, config, and shell modules into focused submodules.

## [0.0.110] - 2026-12-07

### Added
- **The desktop shell runs in its own supervised process (ADR-0297).** The
  compositor starts `tessera-shell` beside itself with a private Wayland
  endpoint, restarts it with a capped backoff after exit or heartbeat
  failure, and retires
  everything a generation held — its panel, work-area reservation and
  keyboard focus — before the next one binds. The shell draws ordinary chrome
  on the private `tessera_shell_v1` panel role, which no other client can see
  or bind, and reads state through the IPC socket. A stopped or crashed shell
  no longer affects input, clients or presentation. Packagers must install
  the new `tessera-shell` binary beside `tessera`.

- **IPC protocol 37.** `Event::NotificationsChanged { revision }` tells
  subscribers that the notification history changed (a post, a dismissal, an
  expiry or do-not-disturb). A subscription never receives an event newer than
  the version it negotiated. The built-in `tessera-shell` scope serves the
  shell process.

### Changed
- **Ordinary chrome is presented by the shell process.** The Dock, Pivot, the
  Control Center with its tray, notification toasts, system readings, the
  Glance HUD and the low-battery barrier run in `tessera-shell`; the compositor
  keeps the overview, the window switcher, the screenshot selector and
  pickers, consent prompts, hot zones and Agent feedback. A toast is timed
  from when the shell receives its notification. Notifications posted while
  no shell is connected remain in the Control Center history. Power and lock
  actions go through the compositor's consent prompt and lock path.
- **Shell panel effects.** Frosted and liquid-glass panels report their
  backdrop shapes with their buffer. The compositor filters the desktop
  beneath them. Tessera pins Optics v0.0.102, which forwards shell component
  damage on drivers that support incremental Vulkan presentation.
- **Dock state belongs to the shell.** `$XDG_STATE_HOME/tessera/dock_state.json`
  keeps its format and location and is now written by `tessera-shell`, still
  seeded from `[dock]` on first run.
- **Chrome features moved to `tessera-shell-client`.** `chrome-dock`,
  `chrome-pivot`, `chrome-control-center` and `full-chrome` are features of the
  shell package; the `tessera` package no longer has them, and its key
  bindings and gestures for shell surfaces are always active.

### Fixed
- The source installer now installs the systemd user-manager drop-in that
  grants the compositor its scheduling limits.
- Updated `serde_json` to address RUSTSEC-2026-0649 and RUSTSEC-2026-0650.

## [0.0.109] - 2026-12-06

### Changed
- **Optics v0.0.100.** Every dma-buf import (client buffers, closing-window
  ghosts, output-target imports, stream capture) goes through the single
  `optics_gfx::Image::import_dmabuf(&Device, DmabufImage)` entry point that
  replaces the per-variant imports. Ownership stays `Borrowed` and every
  descriptor handed to gfx is still a duplicate, so fd lifetimes are unchanged.
- **Scheduling protection is layered, not switched (ADR-0285).** The layer
  modelled four independent questions as one `enabled` flag: may the frame loop
  take a realtime slot, may it take a CPU, what nice should it run at, and how
  much memory may be locked. Only the first two need privilege, so a nested or
  unprivileged session got none of them — and `scripts/run-nested-dev.sh` is
  nested by definition, so the documented development loop ran the frame thread
  at `nice 0` in direct competition with every `cargo` worker. `SchedPlan` now
  carries `FrameClass` (`Realtime` | `Unprivileged`), an independent pin mask,
  `frame_nice`, and a `MemoryLock` policy. `frame_nice` is applied in **both**
  classes; a nested session resolves through
  `without_privileged_elevation()` and keeps the nice. `scheduling.pin_frame`
  now defaults to **false** — the frame loop's one serial burst of work needs
  the scheduler's freedom to use a second core, and its protection from a
  compile is priority, which applies on whichever core it runs on.
  `scheduling.memory_lock` (`current` | `all` | `off`) replaces an unconditional
  `mlockall(MCL_CURRENT | MCL_FUTURE)`, which made the compositor's own growth
  unreclaimable under exactly the memory pressure a compile creates.
  `delegation::diagnosis` now reports only the limits the resolved plan needs, so
  a nested session that requests nothing privileged is silent instead of being
  told to install a system-level drop-in.
- **Video underlay has its own policy (ADR-0286).** Overlay offload and
  subsurface video underlay were gated by the same `TESSERA_OVERLAY_OFFLOAD`
  environment variable, so a browser `<video>` — which lives on a subsurface and
  is never a legal overlay candidate — could not leave the composite path in any
  default session. They are now independent: `OverlayPlaneAllocation` carries a
  `policy` and an `underlay` bit, `Host` exposes
  `set_overlay_offload_enabled` and `set_underlay_offload_enabled` separately, and
  **underlay is on by default** (`TESSERA_UNDERLAY_OFFLOAD=0` disables it). An
  underlay decides only that the video is not re-sampled into the compositor
  framebuffer; every composited pixel above it is drawn exactly as composition
  drew it, which is why it does not belong behind the overlay hardware-validation
  gate. Each hole is still proven by the complete-set `TEST_ONLY`.
- **A rescan's GPU upload is paced across frames (ADR-0287).** Every application
  icon texture was created in one iteration, so one frame per rescan interval
  carried every `vkCreateImage` the desktop owns — a visible hitch on a
  thirty-second cadence. `IconUpload` uploads `ICONS_PER_FRAME` textures per
  frame and publishes the catalog in the step that also installs the cache, so no
  frame carries more than `ICONS_PER_FRAME` uploads. A rescan that resolves an
  identical catalog now uploads nothing instead of rebuilding identical textures.
- **An over-capacity damage set no longer collapses to a full-output repaint
  (ADR-0288).** `normalize_damage_rects` bounds a frame's damage at 64 rects.
  Above that it returned the bounding box of the whole input — and the box of a
  top chrome band plus a bottom dock band is the entire output, so exactly the
  busiest frames lost all localization and became full-output repaints: the 16F
  round trip and every full-target pass the damage pipeline exists to avoid.
  The fallback now groups rects into row bands (a rect joins every band it
  overlaps vertically; each band is the exact union of its members), so two
  vertically separated areas stay two strips. Coverage remains exact, the result
  always fits the engine's capacity, and the non-overflow path is unchanged.
  Both fallbacks now read the whole input rather than the partial decomposition
  — feeding them the prefix would have stranded every unprocessed rect, the
  stale-pixel failure the function's own comment warns about.
- **`Server::output_infos()` returns a borrow.** The frame path asked for the
  output list six to eight times per presented frame and each call cloned every
  `OutputInfo` (connector name and available modes included).
  `output_infos_owned()` exists for the callers that really need to own it.

- **Window state is observed once per frame and diffed into facts (ADR-0284).**
  Every consumer of window state derived it independently — the snapshot
  fan-out, damage assessment, the presentation-group plan, and each render pass
  all called `Server::windows()`/`render_windows()` — and every consumer reacted
  to *any* change, because the only signal was a `u64` content hash that
  included `position`. Dragging a window therefore set the shell's `dirty` flag
  on every frame (a full chrome layout plus display-list rebuild), re-cloned the
  whole window list several times, re-planned presentation groups, repainted a
  full-width dock damage band, and broadcast `WindowsChanged` to every IPC
  subscriber — 120 times a second, to report a number no subscriber acts on.
  `tessera-desktop::window::diff` now owns the vocabulary (`Geometry`,
  `Change`, `Diff`, and `Scope` with `membership` / `placement` / `metadata`
  facts), `tessera-wayland::Derived` is the single per-frame observation, and
  each consumer asks its own question: a drag is `placement_only` — it repaints
  and recomposes and does nothing else. `Shell::set_windows` and
  `ChromeUpdate::{Windows, AllWindows}` carry `identity_changed` /
  `membership_changed` instead of unconditionally invalidating the scene. The
  per-millisecond signature memo is deleted; it existed to make repeated
  derivations cheap, and there is now one derivation. `windows_filtered` indexes
  the surface table once for parent and modality resolution instead of
  rescanning it per window (O(windows × surfaces) on a browser's subsurface
  tree), and `WindowShadowStyle::reach` is the single definition of shadow
  footprint, consumed by damage assessment and the shadow renderer alike.
- **An interactive resize configures the client once per dispatch pass.** Each
  pointer motion event used to allocate a state array and post
  `xdg_toplevel.configure` + `xdg_surface.configure`, so a high-resolution mouse
  made the client rebuild its buffer several times per displayed frame for
  intermediate sizes that were never composited. The model still follows every
  event; the wire configure is coalesced per pass and `finish_interactive` posts
  the authoritative final size.
- **The translated message catalog is generated, and builds are 5 minutes
  faster (ADR-0283).** `tessera-i18n` used to derive `serde::Deserialize` on a
  292-field struct and parse embedded TOML at startup. Instantiating that
  visitor is one ~300k-line IR function; LLVM spent 294 s of a 320 s compile in
  `LLVM_thinlto`, on a single core, at the end of every build of the six
  packages `scripts/run-drm-dev.sh` builds — which is what made a build appear
  to hang "at 224 of 228" units. The locale TOML files are now the single
  source of truth, `cargo run -p xtask -- i18n --write` renders
  `crates/tessera-i18n/src/messages.rs` as flat `match` tables, and
  `cargo run -p xtask -- i18n` fails closed on a stale table, a missing or
  unknown key, catalogs out of order, differing placeholders, untranslated
  copy, and an interpolation method that disagrees with its message. A clean
  six-package `release-fast` build drops from 5 m 21 s to 45 s, and the crate
  no longer depends on `serde` or `toml`.

## [0.0.108] - 2026-12-04

### Changed

- **Optics v0.0.99 adopted, and Tessera's shaders now compile in `build.rs`
  (ADR-0282).** The workspace's Optics pin moves from `v0.0.96` to `v0.0.99`,
  the release that completes the shader-module contract (Optics ADR-0197 /
  ADR-0199), adds `optics_build::compile_shader`, and fixes the
  offscreen-format lifetime. `tessera-material` and `tessera-scene` no longer
  `#embed` `.spv` files or hand-maintain push blocks: their build scripts call
  `optics_build::compile_shader`, which runs `optics-sc` into `OUT_DIR` and
  emits the reflected push struct, offsets, push extent, storage format,
  content hash and a ready-made module descriptor. There is no committed
  `.spv`/`.shader.h`, no `scripts/compile-shaders.sh`, and no CI freshness
  gate; a Cargo build needs `optics-sc`, `slangc` and `spirv-val`, discovered
  through the installed or sibling Optics. Material filters keep the module
  beside the pipeline so their deferred passes name it and gfx rejects an
  rgba8/rgba16f output mismatch at registration instead of producing a black
  frame. The shader sources were simplified to fit reflection: device addresses
  are pointers, the scene MVP is four reflected `vec4` columns, and the
  liquid-glass block drops dead policy words.
- **Scene pipelines prove their vertex and fragment contract.** The generated
  module descriptors carry the vertex shader's reflected input list and the
  fragment shader's colour-output count. `tessera-scene`'s three-attribute
  binding (position/normal/uv) and its one-target fragment pair are now
  validated by `optics_gfx_graphics_pipeline_create` (Optics ADR-0199) instead
  of being trusted hand-written descriptors.
- **UI affordances that were previously assembled by hand moved into widgets.**
  The Settings search field carries its magnifier as the text field's own
  leading adornment, so caret, selection, scroll and hit-testing start after
  it. The Control Center portrait uses `image_rounded`, clipping the texture to
  the circular disc it sits on. Optics' literal-theme change is adopted as-is:
  `transparent` is now a real value, so the lock theme's explicit transparent
  field no longer gets replaced by a palette colour.

### Fixed

- **The frame loop's realtime/nice/`mlockall` grants actually take effect.**
  `LimitRTPRIO` / `LimitNICE` / `LimitMEMLOCK` on `tessera.service` are clamped
  by the systemd **user manager**, which logind starts with the PAM defaults
  (`0 / 0 / 8 MiB`), so every session ran the frame thread at `SCHED_OTHER`
  nice `0` with `mlockall` failing — the exact starvation ADR-0199 exists to
  prevent, and the cause of multi-second frame stalls, input lag, and
  `Atomic update failure on pipe A` storms under a compile load. The
  grant now ships as a `user@.service` drop-in
  (`system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf`,
  installed by the core package), and the compositor verifies the *effective*
  limits at startup and logs one line naming the missing file and reload
  instead of a per-thread warning that told operators to do what they had
  already done ([ADR-0280](docs/adr/0280-scheduling-privilege-is-granted-by-the-user-manager.md)).
- **A lost DRM master suspends presentation instead of retrying into a
  rejection.** A VT switch revokes master before libseat delivers the seat
  `Disable` event, so commits failed with `EACCES`/`EPERM` while the backend
  still reported itself active: one field VT round-trip produced ~1 900
  rejected commits and 3 768 warning lines in a minute while the screen showed
  a stale frame. A rejected commit (or an unreadable DRM event) now records the
  loss once, `is_active()` turns false, presentation suspends, and only the
  seat's `Enable` restores it ([ADR-0281](docs/adr/0281-session-loss-and-service-stop-are-bounded.md)).
- **Logging out no longer `SIGKILL`s `tessera-networkd`.** The service joined its
  worker after `SIGTERM`, but a connected client holds a command-channel sender,
  so the join had no bound and the unit's stop timeout killed it — every logout
  ended in `Failed with result 'timeout'`. The stop path now unlinks the socket,
  sends `Shutdown`, and joins within 2 s, abandoning a worker parked in a
  backend call ([ADR-0281](docs/adr/0281-session-loss-and-service-stop-are-bounded.md)).

### Added

- **Packaging owns the scheduling delegation.** The install manifest gains the
  `user@.service` drop-in, and the validation section shows how to confirm the
  grant with `/proc/<pid>/limits` (the only source that reports it;
  `systemctl show` reports the request).

## [0.0.107] - 2026-12-03

### Changed

- **Optics v0.0.96 adopted.** Every `ming2k/optics` workspace dependency
  (`optics-gfx`, `optics-gfx-sys`, `optics-ui`, `optics-ui-sys`, and
  `optics-build`) is re-pinned to `v0.0.96`, the release that replaces the
  runtime inspector with in-process DevTools, makes split handles draggable,
  and makes trees, datagrids, and composite widgets keyboard-complete. Tessera
  consumes `optics-gfx` and `optics-ui` directly rather than through
  `optics-app`, so the retired inspector API has no call sites here. The
  install and CI static-link checks now recognize any `liboptics_*.so` instead
  of enumerating the libraries Optics has retired, and the build, packaging,
  tutorial, and setup guides name the new pin.
- **Build-and-run documentation split by audience.** The contributor-only
  `docs/dev/build-and-run.md` guide is retired. User-facing build and startup
  instructions moved to
  [How to Build and Run Tessera](docs/how-to/build-and-run.md), and the daily
  source-tree loop — `cargo run` profiles, debugger attach, hot-reload
  boundaries, and manual checks — moved to
  [Local Verification](docs/dev/guides/local-verification.md). Both pages document how
  to build, run, and debug one companion binary without rebuilding the
  whole package set. `docs/dev/guides/setup.md` keeps prerequisites and the
  canonical-versus-local worktree choice and points at both.
- **The `release-fast` profile keeps symbolication (ADR-0279).** The profile now
  declares `debug = "line-tables-only"` and, critically, `strip = "none"`:
  Cargo inherits `strip = "symbols"` from `[profile.release]`, which silently
  discarded the requested debuginfo and left `perf` samples and panic
  backtraces unresolved. `cargo xtask check-profile` fails closed on that
  contradiction, on a shipping profile that stops stripping, and on a
  diagnostic profile that enables LTO or drops to one codegen unit. CI also
  asserts that shipped binaries carry no symbol table.
- **Development previews are Cargo examples (ADR-0278).** The `dev-preview`
  feature and the `tessera-lock-preview` / `tessera-settings-preview` binary
  targets are removed. Run the previews with
  `cargo run -p tessera-lock --example lock-preview` and
  `cargo run -p tessera-settings --example settings-preview`; built
  executables are in `target/<profile>/examples/`. Release builds can no
  longer produce them under any flag, CI now lints and tests them, and
  `xtask check-install-manifest` no longer lists them. The Settings window
  runtime (`tessera_settings::app`) and the lock renderer
  (`tessera_lock::render`, `tessera_lock::profile`) are now library modules.
  PAM stays in the `tessera-lock` binary. The preview guide moved to
  `docs/dev/guides/verification/previews.md`.

### Removed

- **Unused chrome compatibility aliases.** `tessera_shell::component::{Panel,
  PanelEvents, Language}` are removed instead of kept as legacy spellings.
  `Chrome`, `ChromeEvents`, and `tessera_i18n::{Localizer, Message}` remain the
  canonical names.
- **Dead motion helpers and the blanket motion re-export.**
  `tessera_shell::widgets::motion` no longer re-exports every
  `optics_ui::motion` name behind `#[allow(unused_imports)]`; it publishes only
  the names chrome actually uses plus `blend`, so the compiler keeps the list
  honest. `frame_dt` (a pass-through alias of `optics_ui::motion::dt_clamp`),
  `stagger`, and `spring_advance_substep` had no call site and are gone;
  `crates/tessera-shell/clippy.toml`'s INV-ARCH-49 guidance now names only
  helpers that exist.

### Fixed

- **Show Desktop no longer owns a production panic site.** `toggle_show_desktop`
  compared the saved layout through `as_ref()` and then re-read the field with
  `.expect("checked Some")`. It now claims the snapshot once with `take()`,
  which is the same behaviour with no panic path and no second lookup, so
  `tessera-wayland` returns to its 28-site `check-panics` baseline. Separately,
  `tessera-lock` had drifted to 3 sites against a baseline of 4; the baseline is
  lowered to match rather than left as slack.

- **Screenshots honor the XDG user-directories file.** The default
  `[screenshot] save_dir` and `tessera display capture` now read
  `XDG_PICTURES_DIR` from `$XDG_CONFIG_HOME/user-dirs.dirs` (what
  `xdg-user-dir PICTURES` reports, including localized and user-moved
  Pictures directories) instead of assuming `~/Pictures`. The
  `XDG_PICTURES_DIR` environment variable remains as the fallback for setups
  that never wrote the file, followed by `~/Pictures`.

## [0.0.106] - 2026-11-27

### Changed

- **Optics v0.0.89 adopted.** Every `ming2k/optics` workspace dependency
  (`optics-gfx`, `optics-gfx-sys`, `optics-ui`, `optics-ui-sys`,
  `optics-motion`, `optics-build`) is re-pinned to the `v0.0.89` tag, which
  provides the per-corner `optics_ui::CornerRadii` layout API used by the
  in-bounds hot zones (ADR-0267). Release binaries still embed the Optics
  archives statically.
- **First-party crates carry the `tessera` namespace prefix (ADR-0263).**
  `xtask package-conformity` now enforces the `tessera-<role>` package naming
  and placement rule for every workspace package.

### Added

- **Native `wp_linux_drm_syncobj_v1` explicit synchronization (ADR-0266).**
  The Wayland server now compiles and advertises `wp_linux_drm_syncobj_manager_v1`
  (version 1) whenever the matching DRM render node supports
  `DRM_CAP_SYNCOBJ_TIMELINE`, enabling modern GPU clients (Chromium/Chrome,
  Firefox, Mesa EGL/Vulkan WSI) to synchronize DMA-BUF acquire and release
  points directly on DRM timelines.
- **Per-output KMS overlay offload and zero-GPU overlay-only fast-path commits
  (ADR-0268).** Removed the mutual exclusion between per-output render targets
  and `TESSERA_OVERLAY_OFFLOAD=1`, split Primary vs. in-place overlay client
  damage assessment, fixed `probe_overlay` primary geometry on secondary
  mode-sized targets, and added `Host::present_overlay_only` so steady-state
  windowed overlay buffer updates skip Vulkan rendering and Primary plane
  commits entirely.

### Fixed

- **Direct-scanout exit panic in `sync_file` fence merging and related KMS
  synchronization defects (ADR-0264).** Exiting direct scanout for a full-output
  GPU client (such as Flatpak Chrome) on an explicit-sync DRM session panicked
  in `tessera_platform::sync::merge_sync_fences` because the 11-byte
  `b"tessera-kms"` label was copied into a 10-byte slice. The `SYNC_IOC_MERGE`
  label is now encoded at compile time via `const fn` with an ABI size
  assertion; `Option<OwnedFd>` is replaced by a typed fail-safe
  `CompletionFence` (`Signaled | Live | Unmerged`) so merge failures never
  release live client DMA-BUFs early; `commit_scanout` checks `OUT_FENCE_PTR`
  completeness against `targets.len()` rather than total display count (and
  eliminates its `.expect()` and `hdr_output_metadata_bytes` slice copies);
  multi-target direct scanout merges all targets' fences; and
  `xtask check-panics` now tracks production `.copy_from_slice(` calls.
- **Per-output scoped buffer retirement and per-output retained completion
  fences (ADR-0265).** Replaced the global retired-buffer release sweep and
  global `last_composited_fence` with per-output consumer tracking and
  `RetainedOutputFences`, so flipping or entering direct scanout on one output
  never releases another output's live client buffers or clobbers its retained
  fence. `DMA_BUF_IOCTL_IMPORT_SYNC_FILE` errors now log and wait on the live
  fence before posting `wl_buffer.release`, and unmerged-fence timeouts
  synchronize both the KMS backend (`wait_presented`) and Vulkan device.
- **Half-clipped bezel hot zones and ghost pixels on live frames (ADR-0267).**
  Hot-zone edge tabs and corner arcs were placed at negative or overflowing
  coordinates and relied on viewport clipping. `optics-ui` clamps placements
  into the viewport, so corners became full circles, edge tabs doubled to
  14 px pills, and the under-reported damage scissor sliced them in half and
  left ghost pixels across swapchain slots. Screenshots hid this because they
  re-render with full damage. Hot zones now paint strictly in-bounds
  bezel-flush geometry (`HotZones::bezel_flush_geometry`) using Optics
  ADR-0175's per-corner analytic squircle SDF: square on the bezel-facing
  vertices, rounded with continuous curvature on the desktop-facing ones.
  Damage now matches paint exactly: per-slot dirty tracking covers every
  visual state change, `Chrome::pointer_damage_regions` returns bounded slot
  footprints instead of escalating pointer motion to `FrameDamage::Full`,
  suppressed slots retire immediately instead of running empty decay frames,
  and hover dwell advances in `prepare_frame()` so the accent no longer
  flickers to neutral on the summon frame. `LayoutOpts` call sites across
  `tessera-design`, `tessera-shell`, and `tessera-settings` migrate from
  `radius` to `optics_ui::CornerRadii`.

## [0.0.105] - 2026-11-27

### Changed

- **Optics v0.0.88 (Optics ADR-0174) adopted; Tessera owns what Optics
  retired (ADR-0262).** Optics no longer ships its material, scene or SVG
  libraries or a bundled icon pack, so:
  - the frosted and liquid-glass chrome filters live in the new
    `tessera-material` crate;
  - the glTF 2.0 / VRM scene runtime and depth-tested mesh renderer behind 3D
    wallpapers and VRM portraits live in the new `tessera-scene` crate, rebuilt
    on the Optics gfx public RHI (`optics_gfx_buffer`,
    `optics_gfx_graphics_pipeline`) so released meshes and materials retire
    safely past in-flight frames;
  - chrome glyphs are `tessera_design::icons::Glyph`, registered on every
    optics-ui context at creation.

  Both crates compile their C statically and embed precompiled SPIR-V, so
  building Tessera needs no shader compiler. After editing a `.slang` file,
  run `scripts/compile-shaders.sh`; `--check` verifies the committed SPIR-V.

### Removed

- **Build prerequisites `optics-scene` and `optics-svg`.** Packagers need only
  `optics-gfx`, `optics-ui` and `optics-text` from Optics v0.0.88.
- **glTF tagged-colour (ICC/LUT) texture decoding and the analytic
  vector-coverage scene material**, which depended on gfx internals. 8-bit
  glTF textures are still decoded from sRGB into 16F targets.

## [0.0.104] - 2026-11-26

### Added

- **In-process `librsvg-2.0` + `cairo` SVG decoding for theme and application
  assets (ADR-0261).** `tessera-assets` now rasterizes application icons, tray
  icons, HUD symbols, and XDG SVG/SVGZ cursor themes in process through system
  `librsvg-2.0` (>= 2.48) and `cairo`, supporting `<style>` CSS stylesheets,
  `<use>`, `<clipPath>`, `<mask>`, `<filter>`, gradients, `rgba()`, and `<text>`
  with zero-conversion premultiplied BGRA8 output on little-endian Linux and
  memory-only loading with no base URI (`[INV-ASSET-10]`).
- **Concurrent multi-VT session isolation.** Paired idle control sockets
  (`tessera-idle.sock`) now follow `TESSERA_IPC_SOCKET`'s parent directory, and
  `tessera`, `tessera-idle`, `tessera-settings`, `tessera-launch-services`, and
  the `scripts/run-drm-dev.sh` / `scripts/run-nested-dev.sh` launchers isolate
  per-session sockets and environments so concurrent VT sessions do not contend.

### Changed

- **Aspect-preserving raster icons and contain-aligned cursor hotspots.**
  `tessera-assets::decode_bytes` now contain-fits non-square raster icons into a
  transparent square instead of stretching them, and `VectorDocument::hotspot` /
  `normalized_hotspot` align with uniform `CONTAIN` fitting and non-zero
  `viewBox` origins.
- **`tessera-assets` and `tessera-image` discover system codec libraries via
  `pkg-config`.** `tessera-assets` drops its `optics-svg` dependency edge
  (keeping `optics-svg-sys` only where `optics-ui` links built-in glyphs), and
  `tessera-image` probes `libpng16`, `libturbojpeg`, `libwebp`, and
  `libwebpdemux` via `pkg-config`.

### Removed

- **Obsolete `scripts/measure-scanout.sh`** and its reference from
  `docs/reference/rendering.md`.

## [0.0.103] - 2026-11-26

### Added

- **Unified in-memory observability event bus (ADR-0260).** IPC protocol v35
  extends `JournalEntry` with `topic` (`EventTopic`), `ts_wall_ms`, and
  `correlation_id`, adds optional `topics` filtering to `GetJournal` and
  `SubscribeJournal` (with zero-copy `Arc<JournalEntry>` fan-out), and adds
  `PublishEvent` so authorized components such as `tessera-mcp` can publish
  semantic observability events onto the shared bus.
- **Swappable chrome materials.** `[appearance] material` (and Settings →
  Appearance → Material) chooses what every chrome surface is made of:
  `opaque` (default), `translucent`, `frosted` or `liquid-glass`. The Dock,
  Control Center, notifications, battery alert, OSD, prompts and menus switch
  together. The choice is a preference capped by ceilings: high contrast
  always draws `opaque`, and the power rules below lower it further
  (ADR-0252). `DesktopPreferences` gains a `material` field over IPC.
- **Frosted and liquid-glass chrome.** While either is in effect, the
  compositor captures the desktop beneath each chrome body, blurs it and runs
  Optics' frosted or liquid-glass filter under the body's tint. The capture
  covers only the bodies and their blur reach, and nothing is allocated under
  `opaque` or `translucent`. A capture failure falls back to `translucent`
  for the session (ADR-0253). Tessera now links `optics-material`. The
  Control Center's cards, app menus, the tray popover and the screenshot
  loupe now follow the material too; the Control Center had stayed opaque
  under every material.
- **Power-aware materials.** `[appearance.material_power]` caps the material
  on battery (default: no limit; also Settings → Appearance → On battery), at
  low battery (default `translucent` at or below 20%) and in power-saver mode
  (default `translucent`). The material follows the power source as it
  changes, and Settings → Appearance says when a rule is lowering it.
  `SystemStatus` gains `power`, `SettingsSnapshot` gains `material`, and
  `DesktopPreferences` gains `material_power` over IPC.
- **Hot Zones.** The four screen edges and four corners can each summon one
  chrome surface: the Dock, the Glance HUD, Overview, the Control Center or
  Pivot (ADR-0254). Approaching a bound zone fades in a thin affordance flush
  with the edge, and only a narrow strip against the edge triggers, so window
  buttons near an edge stay clickable. Zones are silent under a fullscreen
  window and cost nothing while idle. Defaults follow `[dock] position`: the
  Dock on its edge, the Glance HUD on the top edge, Overview on the top-left
  corner and the Control Center on the right edge. Configure them with the
  new `[hot_zones]` table (`proximity_px`, `hover_dwell_ms`,
  `[[hot_zones.binding]]`). Invalid bindings are rejected at load.
- **Glance HUD.** A read-only pill near the top centre shows the time, the
  workspace position and the machine's Wi-Fi, Bluetooth, battery, volume and
  Do Not Disturb state for about two seconds (ADR-0255). Double-tap `Super`,
  switch workspaces, or use its Hot Zone to raise it. It never takes input.
  It is localized, so the readout follows the session language.
- **Per-window controls on Dock live previews.** Hovering a preview card
  shows `▲` (keep on top) and `×` (close) for that exact window, a window
  kept on top shows a persistent `▲` badge, and right-clicking a card opens
  a menu scoped to that window (ADR-0256). Moving from a tile to its previews
  no longer collapses them when the path skims neighbouring tiles.
- **`Super+Shift+T` toggles always-on-top** for the focused window. The new
  `always_on_top` key binding action can be rebound with `[[keybind]]`.
- **The Dock can sit on the top edge.** `[dock] position` accepts `"top"`.
- **`TESSERA_IPC_SOCKET` selects the session IPC socket** (ADR-0257). The
  compositor, `tessera-idle`, the `tessera` CLI, `tessera-settings` and
  `tessera-mcp` resolve the socket as an explicit flag, then
  `TESSERA_IPC_SOCKET`, then `$XDG_RUNTIME_DIR/tessera.sock`. The value must
  be absolute: the compositor refuses to start on an empty or relative value,
  and clients refuse to connect. It changes only the endpoint, never scope or
  lock-screen checks. A nested session can now run inside a host Tessera
  session without the two contending for one socket.
- **`tessera-settings-preview` contributor harness.** Behind the non-default
  `dev-preview` feature, it runs the production Settings window against an
  in-process wire-level mock IPC server with deterministic hardware presets
  and fault modes (ADR-0257). It is never built for, or installed by,
  distribution packaging.

### Changed

- **Fullscreen output ownership is stacking-aware (ADR-0259).** Raising a
  non-fullscreen window above a fullscreen window on the same workspace now
  drops `SpaceUse` out of `Fullscreen` while keeping the fullscreen window
  stacked underneath, so the Dock, Hot Zones, and Control Center stay
  reachable for pointer workflows. Returning the fullscreen window to the top
  restores `SpaceUse::Fullscreen`.
- **Direct-scanout diagnostics name the blocker and log state changes.** A
  `visible-shell-pixels` rejection names the chrome component behind it
  (`direct scanout blocked: visible-shell-pixels (Pivot)`). The info line is
  written once per change instead of every 5 s while a fullscreen client is
  blocked. A blocker that holds a fullscreen client for 30 s gets one warning,
  and startup warns when idle chrome would block direct scanout. Rejection
  counts and direct/composited frame totals moved to a debug-level summary.
- **The Dock holds only applications.** The bento reading column (Wi-Fi,
  Bluetooth and battery rows) and the workspace pager are removed from the
  Dock. Its strip is the Applications tile, pinned tiles and running tiles
  (ADR-0255, superseding ADR-0218). Machine state and workspace position now
  live in the Glance HUD.
- **An autohidden Dock leaves nothing on screen.** The collapsed capsule and
  its reveal corridor are gone. A hidden Dock is summoned by its edge Hot
  Zone and slides in along any edge (ADR-0254, superseding ADR-0198). The
  Dock's resting gap to its edge is 4 px instead of 12 px (ADR-0251), so a
  pinned (non-autohide) Dock reserves 8 px less work area.
- **Multi-window application menus stop guessing.** With more than one
  window, the Dock's application menu omits Maximize/Restore and Always on
  Top, which used to act on an arbitrary window. Those actions are on each
  live preview card instead (ADR-0256). The menu's window list marks windows
  kept on top with `▲`.
- **Chrome bodies are a neutral dark gray, fully opaque.** The default
  `opaque` material replaces the 236–250-alpha navy bodies with Apple-style
  neutral grays at alpha 255 (dark panels `#1C1C1E`, menus `#2C2C2E`).
- **Notification toasts have a body.** Toasts are now floating chips in the
  shell's material instead of bare text over the desktop. They remain
  display-only and three-second transient (amends ADR-0083).
- **Adopt Optics v0.0.87.** Every Optics pin moves from `v0.0.86` to
  `v0.0.87`, which orders deferred effects against multi-pass Canvas writes.
  This fixes a window shadow that disappeared for a frame when two shadows
  were rebuilt at once, such as on a focus change. The release also makes
  optics-scene's system image codecs opt-in (`tessera-avatar` supplies its
  own decoder) and fixes a UI store hang on shrink. Tessera now also links
  `optics-material`.
- **`scripts/run-nested-dev.sh` isolates config and IPC.** It now also
  isolates `XDG_CONFIG_HOME` (default `/tmp/tessera-dev/config`) and
  `TESSERA_IPC_SOCKET` (default `/tmp/tessera-dev/tessera.sock`), so a nested
  run never touches `~/.config/tessera/config.toml` or a host session's
  socket. It also seeds `[ipc.scope_executables]` so the workspace-built
  Settings opens writable under every profile.
- **Contributor testing docs became verification docs.** `docs/dev/testing/`
  is now `docs/dev/guides/verification/`, because its pages are procedures a person
  runs against a live system, not automated tests. Pages are renamed by class:
  `manual-verification.md` (playbook), `surface-verification.md` and
  `vt-drm-verification.md` (procedures), `multi-output-acceptance.md` and
  `network-hardware-acceptance.md` (release gates). A new
  `support-matrix.md` records what is verified, where, and when. Two new
  standards split the rules: `docs/dev/standards/testing.md` (runner, layout,
  unit and `live_*` tests, automation boundary) and
  `docs/dev/standards/verification.md` (the verification ladder, document
  structure, writing rules, and status vocabulary).

### Deprecated

- **`[dock] autohide_dwell` is ignored.** The reveal dwell now belongs to the
  Dock's Hot Zone: set `[hot_zones] hover_dwell_ms` (milliseconds) instead.
  Existing files keep loading, and the compositor logs a deprecation warning
  at startup and on reload while the key is set.

### Removed

- **Local durable hash-chained audit store and offline `tessera audit` CLI
  (ADR-0260).** Removed on-disk JSONL hash-chain persistence, HMAC-SHA-256
  checkpoints, 64 MiB gzipped segment sealing, exclusive file locking,
  fail-stop (`abort()`) storage guards, the `tessera audit status|verify|export|prune`
  subcommands, and the disk-quota keys under `[audit]` (`max_total_bytes`,
  `min_free_bytes`, `segment_bytes`, `retain_segments`). `[audit]` now
  configures only `capacity` (default `4096`, range `64`–`65536`) for the
  in-memory FIFO ring buffer.

### Fixed

- **Client custom cursors render on DRM and keep direct scanout (ADR-0258).**
  Eligible `wl_pointer.set_cursor` SHM surfaces are now offloaded onto the KMS
  hardware cursor plane so fullscreen games and apps with custom cursors keep
  direct scanout, asynchronous tearing flips, and cursor-only motion updates.
  Ineligible client cursors now render through the per-output DRM overlay pass
  instead of disappearing.
- **Fullscreen games and video bypass the compositor again.** Pivot never
  declared when it draws, so it inherited an always-visible default and
  vetoed direct scanout in every session, even while closed. Every fullscreen
  frame was composited at full output resolution: about 25–40% Render-engine
  load on an Arrow Lake-P iGPU, where direct scanout costs none. A closed
  Pivot now stands down.
  `Chrome::requires_composition` no longer has a default, so every component
  must state when it draws. Regression tests assert that the runtime's idle
  chrome set never blocks direct scanout.
- **Root test suites find workspace binaries under a custom
  `CARGO_TARGET_DIR`.** `tessera-test-support` joined binary names to the
  target root instead of its profile directory, so every end-to-end suite
  that spawns `tessera` failed when `CARGO_TARGET_DIR` was set. The profile
  directory is now derived from the test executable's own path, which also
  covers `--profile` and `--target`.
- **The keyboard shortcut reference matches the shipped bindings.** It no
  longer lists an unbound `Super+A` launcher shortcut, and it names Pivot
  rather than its predecessor Prism for `Super+Space`.

## [0.0.102] - 2026-11-24

### Changed

- **Adopt Optics v0.0.86.** The workspace pins Optics `v0.0.86` (from
  `v0.0.85`), picking up `optics-build`'s falsy-value handling for
  `OPTICS_STATIC` / `OPTICS_DYNAMIC` (so shell overrides such as
  `OPTICS_DYNAMIC=0` take effect over a worktree `.cargo/config.toml`),
  expanded Optics unit, GPU-integration, and E2E test coverage, and tooling
  cleanup. Contributor setup, packaging, getting-started, DRM, and rendering
  docs are updated to match `v0.0.86`.
- **Self-delegating Interaction Domain sandbox tests.** Kernel-level cgroup
  sandbox tests in `tessera-launch-services` now automatically re-execute
  themselves inside a transient `systemd-run --user` unit with
  `Delegate=cpu memory pids` when the outer test runner lacks controller
  delegation, so `cargo nextest run -p tessera-launch-services` exercises them
  directly without a separate shell wrapper.
- **Streamlined nested and DRM development launchers.** `scripts/run-drm-dev.sh`
  and `scripts/run-nested-dev.sh` add `--build-only`, `--no-build`,
  `--profile`, `--help`, and `--` argument forwarding, build all supervised
  companion binaries (`tessera-idle`, `tessera-lock`,
  `tessera-network-system`, `tessera-cast`, `tessera-settings`), isolate
  `XDG_STATE_HOME` alongside `XDG_DATA_HOME`, auto-detect local Optics
  worktrees when deciding `--locked`, honor explicit `TESSERA_PREVIEW=""`, and
  execute the compiled `tessera` binary directly (wrapping the DRM compositor
  in `dbus-run-session`).

### Fixed

- **Prevent `dbus-update-activation-environment` from stalling startup on
  isolated D-Bus sessions.** Compositor session startup now passes `--systemd`
  only when `DBUS_SESSION_BUS_ADDRESS` targets the user's systemd session bus
  (`$XDG_RUNTIME_DIR/bus`), detaches the helper from the frame pin, and bounds
  waiting to 2 seconds so private `dbus-run-session` buses or unresponsive
  daemons never stall startup.

### Removed

- **Removed retired cursor generator and sandbox wrapper scripts.** Deleted
  `scripts/prepare-tessera-cursors.py` (the SVG cursor themes under
  `assets/cursors/` are maintained directly in-tree) and
  `scripts/test-interaction-domain-sandbox.sh` (superseded by self-delegating
  tests in `tessera-launch-services`), and updated documentation and source
  comments accordingly.

## [0.0.101] - 2026-11-24

### Changed

- **Default to static Optics linking for canonical and release builds.**
  Workspace dependencies on native Optics crates (`optics-gfx`, `optics-scene`,
  `optics-ui`, `optics-svg`, and their `-sys` crates) now enable the `static`
  Cargo feature so canonical and release binaries embed `liboptics_*.a`
  archives and carry no runtime dependency on pre-1.0 Optics SONAMEs. Linked
  development worktrees copy `.cargo/optics-local.toml` to `.cargo/config.toml`,
  which sets `[env] OPTICS_DYNAMIC = "1"` for fast shared-library iteration
  against `../optics/build`; distribution packagers can also set
  `OPTICS_DYNAMIC=1` to link shared system libraries. Crate build scripts
  deduplicate `rpath` entries and emit `-Wl,--disable-new-dtags` / `-Wl,-rpath`
  only when non-empty directories are present, and CI verifies with `readelf`
  that none of the eight release binaries dynamically link `liboptics_*.so`.
- **Adopt Optics v0.0.85.** The workspace pins Optics `v0.0.85` (from
  `v0.0.83`), picking up the `v0.0.84` Rust `-sys` bindgen type-ownership,
  dependency-prefix, and static-link CI fixes and the `v0.0.85` fixes for
  canonical image plan handles and deferred-pass tracking across `DisplayList`
  snapshots. Contributor setup, packaging, getting-started, and rendering
  reference docs are updated to match `v0.0.85`.

## [0.0.100] - 2026-11-23

### Added

- **The root test suites build their sibling binaries before they run.**
  `.config/nextest.toml` gains a setup script, so `cargo nextest run` no longer
  lets a test invoke `cargo build` while the runner holds the target-directory
  lock — the cause of the 30-second timeouts in the three suites that spawn a
  production binary.

### Changed

- **Adopt Optics v0.0.83.** The workspace pins the Optics `v0.0.83` release.
  Its semantic-module rename (Optics ADR-0169, ADR-0170) replaced the codename
  libraries with `optics-gfx`, `optics-text`, `optics-svg`, `optics-scene`,
  `optics-material`, `optics-motion`, `optics-window`, `optics-ui`, and
  `optics-app`; the Rust layer finished that rename, so `FluxDiagnostic` is now
  `GfxDiagnostic` and `optics_scene::LoadError::Flux` is `LoadError::Gfx`. The
  local `[patch]` template, the `xtask` release-pin fixtures, the CI
  `pkg-config` check, the installer, and the developer docs use those names end
  to end. In-tree prose, identifiers, and error variants that named the retired
  engines were renamed to match (`Flux`/`Lens` error variants are now
  `Gfx`/`Ui`, `flux_last_error_detail` is `gfx_last_error_detail`, and the
  damage conversion pair is `to_gfx_damage`/`from_gfx_damage`), and the `*-sys`
  build scripts relay the new `DEP_OPTICS_*` metadata variables. Immutable ADRs
  and historical changelog entries keep their original wording. v0.0.83 also
  defaults the Rust bindings to shared-preferred linking; the installer still
  builds a static Optics tree and sets `OPTICS_STATIC=1`, so released
  executables keep the archives, while `OPTICS_DYNAMIC=1` selects the shared
  objects with an RPATH.

### Removed

- **The `[dev]` escape hatch is gone; a locked session owns the keyboard.**
  `[dev] allow_quit_while_locked` existed so a wedged lock surface could not
  trap a development session, and the configuration reference said it would be
  removed before release. It is removed now: while a session lock is active the
  compositor matches **no** global binding, including the quit shortcuts, so
  input cannot dismiss or tear down a locked session. A configuration file that
  still carries `[dev]` fails to load with a diagnostic naming the table instead
  of being silently accepted; delete the table to continue. Recovery from a
  wedged lock is a VT switch or the session manager, not a compositor shortcut.

### Fixed

- **Hardware-accelerated clients are released on the real fencing signal.**
  Client DMA-BUF release now follows the render target's completion sync file
  instead of a fixed four-frame defer, so a 2–4 slot browser swapchain is no
  longer starved into multi-frame stalls. The `FrameDamage::None` fast path also
  releases retired buffers, so a client that stops committing is never left
  waiting for unrelated damage; implicit-sync sessions request the KMS
  `OUT_FENCE_PTR` and import the compositor's read sync file, and returning from
  direct scanout no longer drops the fence.
- **Mirror composition reuses its cached imports and damage.** A mirror target
  keeps its imported source image for the life of the ring slot and blits only
  the projected source/cursor damage instead of re-importing and repainting the
  full resolution every frame. A software-cursor shape change repaints the
  cursor rectangle, not the whole output.
- **Enhanced Open (OWE) networks are no longer presented as open Wi-Fi.** The
  Kestrel backend mapped `owe` to `WifiSecurity::Open`, so the Control Center
  drew no lock badge and offered a passphrase-less connect on an encrypted
  network. OWE now reports as secured, like the NetworkManager backend already
  did; the connect path still builds an `owe` profile because Enhanced Open
  carries no passphrase.
- **Kestrel backend version check matches the daemon.** `tessera-network-system`
  accepts Kestrel API version `1`, which is what `com.hihusky.Kestrel` has
  published since its first release; the v0.0.98 note that described it as API
  v2 was wrong. The version check carries a regression test that a different
  version is refused by name instead of being read as a compatible layout.
- **The packaged install manifest ships the casting service.** `tessera-cast`
  and `tessera-castd` were installed by `scripts/install.sh` and supervised by
  the compositor, but the documented package manifest omitted them, so a
  distribution package silently lost casting. A new
  `cargo run -p xtask -- check-install-manifest` gate now holds the workspace
  binary targets, the installer, and the manifest in agreement.
- **Every documented relative link and anchor resolves.** A new
  `cargo run -p xtask -- check-docs` gate fails on a dead link or anchor, on a
  user-facing page that links into `docs/dev/`, on a retired repository owner,
  and on an unresolved `<..._VERSION>` placeholder in the front-door docs. The
  KMS overlay validation procedure moved from `docs/dev/testing/` to
  `docs/how-to/kms-overlay-validation.md` so the reference pages that send
  users to it no longer cross the audience boundary.

## [0.0.99] - 2026-11-20

### Changed

- **Default display topology set to `mirror`.** `DisplayTopology::default()`
  now defaults to `Mirror` instead of `Auto` so external displays mirror the
  primary output by default unless configured otherwise.

### Fixed

- **Per-CRTC DRM modeset tracking and shell chrome event draining.** Track
  `modeset_done` per `PlaneSlot` rather than globally on `DrmBackend` so newly
  activated or hotplugged CRTCs receive `ALLOW_MODESET`, and refactor shell
  chrome event draining in `runtime/presentation.rs` with end-to-end display
  mirroring coverage.

## [0.0.98] - 2026-11-19

### Added

- **Kestrel station-networking and Wi-Fi Display P2P backends.**
  `tessera-network-system` gains a Kestrel (`com.hihusky.Kestrel`, API v2)
  station backend, and `[network] backend` now accepts `"kestrel"` in addition
  to `"auto"`, `"networkmanager"`, and `"iwd"`. `auto` prefers Kestrel, then
  NetworkManager, and falls back to iwd only when higher-priority daemons are
  not running; none are D-Bus-activated. `tessera-cast` gains a matching
  `KestrelRadio` (`com.hihusky.Kestrel.P2P` and `com.hihusky.Kestrel.Session`)
  for Wi-Fi Display discovery and P2P group formation, with read-only capability
  probing in `observe`/`probe`.

## [0.0.97] - 2026-11-18

### Added

- **Per-output presentation domains (ADR-0185).** The DRM backend now owns one
  primary-plane slot per CRTC with independent framebuffer retirement, accepts
  composite targets (`present_to`) and direct-scanout targets, and retires each
  page flip on its own CRTC instead of treating every output as one batch.
  Direct scanout is evaluated against the target output's mode rather than the
  union framebuffer, and other outputs keep presenting the composite while one
  output is client-owned. Composite targets skip outputs whose own flip is
  still pending; exported Flux images carry a lease (optics ADR-0168) so the
  ring cannot reuse an image a slow CRTC is still scanning. When every
  physical output has its own covering opaque client, all outputs can enter
  direct scanout simultaneously with target-scoped callbacks and damage. Frame callbacks,
  presentation feedback, and damage acknowledgement are scoped to the outputs
  that actually flipped. Flux is pinned at v0.0.81 (ADR-0168). Two-output
  hardware verification remains pending.
- **Presentation groups and per-output pacing (ADR-0249).** Outputs that share
  a mirror source, touch at the same refresh, or are touched by one spanning
  window form an atomic presentation group. Disjoint groups flip independently
  and the frame loop paces at the fastest group; `wp_presentation_feedback`
  follows each target output's refresh. A spanning mixed-refresh window
  temporarily runs at the slower group's cadence instead of tearing.
- **Per-output DRM presentation targets (ADR-0247).** Each physical output
  now owns a mode-sized target, Flux ring, damage scope, and page flip.
  Extended outputs render their local logical region; mirrors blit their source
  target with letterboxing. Overview, window switcher, live previews, soft
  shadows, 3D wallpaper, and workspace slides also render per output. Capture,
  screenshot freeze, active streams, session lock, and overlay fallback compose
  one dedicated capture image, then upload it into every output target; the
  union image is no longer scanned as the presentation swapchain.
- **Mirrors present through a compositor-owned native target (ADR-0246).**
  DRM mirror outputs now blit the accepted union frame into a mode-sized
  target and commit it 1:1, so they no longer depend on KMS primary-plane
  scaling. The source ring lease is retained until the target frame is
  replaced. Extended outputs and captures still use the union composite.
- **Absolute input devices bind to outputs (ADR-0245).** `[[input.mapping]]`
  maps a touchscreen, tablet, or absolute pointer to a connector. Coordinates
  use the mirror's fitted content rectangle, so letterbox bars clamp to the
  visible edge instead of redirecting touch to a desktop corner. Input Settings
  preserves the bindings; relative motion is untouched.
- **Tentative display edits revert automatically (ADR-0244).** A display
  Apply is now a 15-second preview: Settings shows a countdown and **Keep
  changes**, `tessera display confirm` keeps a CLI role edit, and the
  compositor restores the previous role/mode/scale/position if the deadline
  expires. The timer lives in the compositor, not the Settings client.
- **Mirror or extend physical displays (ADR-0243).** `[[output]]` gains
  `role = "extend" | "mirror"` and `mirror_of`; `[display] topology` defaults
  to `auto`, which mirrors the first smaller external display and extends
  larger ones. The Settings Display page gains a default-topology selector, an
  Automatic/Extend/Mirror output-role selector, and a mirror-source selector;
  `tessera display` reports the effective role and whether it is automatic;
  `tessera display topology` and `tessera display role` expose the same
  operations from the CLI.
  A mirror shares the source's workspace, logical rect, input mapping, and
  capture geometry; the DRM backend scans the source framebuffer rectangle
  and scales it to the mirror's native mode instead of allocating a second
  desktop framebuffer, preserving aspect ratio with centered bars when the
  target aspect differs.
- **Casting on NetworkManager + wpa_supplicant hosts.** `tessera-cast` gains a
  NetworkManager `P2pRadio` (ADR-0242 §6): discovery via the `wifi-p2p` device
  and group formation as a volatile, user-owned profile.
  The authority is selected automatically; `probe` reports it. Discovery is
  verified against the reference TV; group formation awaits a hardware run.
- **Fake-NetworkManager casting suites.** `tests/integration/cast.rs` and
  `tests/e2e/cast_networkmanager.rs` drive discovery, group formation, the
  RTSP session, RTP media, and teardown against a fake NetworkManager on a
  private bus (`tessera_test_support::dbus::PrivateBus`).

- **NetworkManager is the preferred station-network backend (ADR-0242).**
  `tessera-networkd` owns the system D-Bus connection and selects
  NetworkManager or iwd; `[network] backend = "auto" | "networkmanager" | "iwd"`
  makes the choice explicit. `auto` prefers NetworkManager and falls back to
  iwd only when NetworkManager is not running; neither daemon is
  D-Bus-activated. The Control Center gains Wi-Fi scan,
  connect, disconnect, forget, auto-connect, and radio control on
  NetworkManager hosts, with NetworkManager's real signal strength and
  frequency; a missing or broken service is still reported as unavailable.
- **`tessera-network` and `tessera-network-system` split the neutral contract
  from the system backends.** The compositor links only `tessera-network` and
  supervises the service (`crates/tessera/src/network.rs`); NetworkManager/iwd
  D-Bus and the `tessera-networkd` process live in
  `crates/tessera-network-system`. This implements the network half of the
  ADR-0207 process boundary.

- **Settings is a standalone application (ADR-0238).** `tessera-settings
  [PAGE]` opens a resizable window with a categorized sidebar, search, and
  deep links (`tessera-settings display`); a second invocation switches the
  open window to its page and raises it. It reaches the compositor only over
  IPC, follows edits made elsewhere live, holds drafts across a dropped link,
  and shows a banner when the compositor refuses a change. Text fields use the
  standard Wayland clipboard: `Ctrl+C`/`Ctrl+X` publish the selection and
  `Ctrl+V` pastes text from any other client. It claims the new built-in
  `tessera-settings` scope, bound to `/usr/bin` and `/usr/local/bin`; that
  scope commits settings and permits only raising a Settings-owned window. A
  debug compositor also recognizes the `tessera-settings` binary built beside
  it, so `cargo run` development sessions are writable without an allowlist;
  any other unlisted build opens read-only. The window app id and desktop
  entry are `com.hihusky.Tessera.Settings`; packages install that file and its
  icon from `system/share/`.

### Fixed

- **Read-only probes and backend selection never start a daemon.**
  `tessera-cast probe` no longer starts iwd through D-Bus activation, and
  `tessera-networkd` uses only an already-running NetworkManager or iwd. A
  stopped service is reported as unavailable instead of starting a second radio
  manager.
- **WFD IE decoding** now uses the specification's big-endian subelement
  lengths and Device Information bit layout (it misread real sinks).
- **A cast session always leaves a P2P group it formed**, including on early
  error returns and on `SIGINT`/`SIGTERM`; authorization failures are no longer
  retried.

### Changed

- **Dependency: zbus 6 and Rust 1.89.** zbus 6 folds the `zvariant` derive
  macros into the main crate and removes the blocking module, so synchronous
  workers now drive the async API through `zbus::block_on`. This clears the
  unmaintained zbus 5 advisories; the workspace MSRV moves from 1.88 to 1.89.
- **Breaking (contributors): `tessera::wireless` is gone.** The in-process
  `WirelessBackend`, `IwdBackend`, and `MockWirelessBackend` moved to
  `tessera-network` / `tessera-network-system` as `NetworkBackend`,
  `IwdBackend`, and `MockNetworkBackend`. The compositor now consumes pushed
  `NetworkSnapshot`s through `tessera::network::NetworkHandle`; `SystemAction`
  and the Control Center surface are unchanged. The network path adds no `zbus`
  edge; the compositor's existing edges (Bluetooth under `dbus-system`, the cast
  protocol library, and the session-bus tray) are unchanged and remain separate
  isolation decisions.
- **Packaging: `tessera-networkd` is a core installed binary.** It must be a
  trusted sibling of `tessera`; without it the network service reports
  unavailable. See `docs/dev/packaging.md`.
- **Casting keeps its P2P role separate from station networking (ADR-0242).**
  Station networking may move to NetworkManager; `tessera-castd` selects the
  P2P authority independently: NetworkManager's `wifi-p2p` device when it is
  ready (the wpa_supplicant host), or iwd when it already owns the P2P role
  (including NetworkManager's iwd backend). Neither probe starts a stopped
  daemon.
- **The Control Center is a right-anchored sheet (ADR-0239).** Two
  content-sized cards — controls, and the clock over notifications — sit
  against the right edge (stacked on narrow outputs) with the desktop and the
  Dock visible. The header carries the persona plus Settings, Lock, and Power
  (Suspend · Restart · Power off) buttons; Wi-Fi, Bluetooth, Sound, and Cast
  open in-place detail pages; notifications gain **Clear all**; the work-mode
  switch and tray row are pinned in the card's footer with the tray menu
  opening above, so both stay visible while the controls above scroll on a
  short output. Damage is the cards' footprint instead of the full output.
- **Repository layout (ADR-0240).** xtask moved from `tooling/xtask` to the
  root `xtask/` and is no longer a default member. Every gate resolves the
  workspace through `cargo metadata` and works from any directory. Package
  conformity now fails on dependencies not inherited from
  `[workspace.dependencies]` and covers `tests` and `xtask`. The Wayland probe
  sources moved to `crates/tessera-wayland/tests/fixtures/`, and a missing
  probe fails its test instead of skipping. The parallax example config moved
  to `docs/examples/parallax-wallpaper/`. The chrome zero-math invariant
  (ADR-0174) is a clippy `disallowed-methods` rule for `f32::exp`/`f64::exp`
  in `tessera-shell`, and CI now runs clippy across the full workspace.
- **Breaking (packagers): `contrib/` is now `system/` and mirrors the install
  prefix (ADR-0241).** `system/<path>` installs to `/usr/<path>` and
  `system/etc/<path>` to `/etc/<path>`: `tessera-session` moved to
  `system/bin/`, the user units to `system/lib/systemd/user/`, the Settings
  desktop entry and icon to `system/share/`, and the PAM service to
  `system/etc/pam.d/`. `cargo run -p xtask -- check-system-files` keeps the
  tree, file modes, the packaging manifest, and every documented `system/`
  path in agreement, and CI validates desktop entries. The packaging manifest
  lists the portal's files in a separate table that names the portal
  repository.

### Removed

- **Breaking:** settings tabs in the Control Center; edit settings in the
  Settings application.
- **Breaking:** the `command_panel`, `commandpanel`, and `panel` gesture
  action names (use `control_center`), the `TESSERA_COMMAND_PANEL` and
  `TESSERA_COMMAND_PANEL_OPEN` variables (use `TESSERA_PREVIEW=control-center`),
  the `CommandPanelColors` alias, `Chrome::command_panel_active`, and the
  `chrome-command-panel` feature spelling.
- Debug-build demo notifications, tray items, and menus in the Control
  Center.
- `ChromeEvents::dismissed_notification` is now `dismissed_notifications`, an
  ordered list.
- **Breaking (contributors):** `cargo xtask clippy`, `cargo xtask check-motion`
  (replaced by clippy), `cargo xtask optics --verify-api` (a build against the
  pinned tag is authoritative), `tessera_test_support::workspace::fixture`,
  `scripts/check-crate-boundaries.sh`, and the root `test.sh`.

## [0.0.96] - 2026-11-16

### Added

- **KMS overlay offload for one topmost opaque window (ADR-0234–ADR-0237).**
  With `TESSERA_OVERLAY_OFFLOAD=1`, the DRM backend can place a single
  topmost, fully opaque, identity-mapped client surface on a validated overlay
  plane in the same complete-set atomic commit as Primary and Cursor. A
  direct-scanned Primary takes precedence, every rejected candidate falls back
  to composition, and overlay planes remain unallocated by default.

### Changed

- **External tests have one entry point.** The integration and end-to-end
  suites now live in the root `tessera-tests` package, shared harness code is
  in `tessera-test-support`, and large inline test modules live in sibling
  `tests.rs` files. CI runs the flux-free root suites separately.
- **Adopted Optics v0.0.80.** The pin moves to the release that retires the
  MSAA, supersampling, stencil/tessellator, and CPU-supersampling paths in
  favour of unconditional 1x continuous analytic coverage. The GPU tiled
  rasterizer now bins and scans path coverage in compute tiles, lifting the
  former 4096-segment and 64M-evaluation caps, and path
  flattening/stroking grows its scratch buffers instead of enforcing the
  2048-point / 64-contour ceiling. Tessera drops `CanvasAntialias`,
  `CanvasPassOptions::{antialias, skip_stencil}`, and
  `RasterizeOptions::supersample`; self-intersecting fills composite through
  analytic coverage rather than a stencil attachment; and the soft-shadow draw
  uses the `flux_canvas_draw_geometry` descriptor introduced by the single-opts
  migration (Optics ADR-0165 Wave 5). The Rust bindings workspace root also
  moved to the Optics repository root (Optics ADR-0163).

## [0.0.95] - 2026-11-13

### Changed

- **Theme assets have one decoder: `tessera-assets` (ADR-0233).** The compositor
  and the shell no longer keep separate copies of the raster/vector icon decoder.
  The crate owns SVG/SVGZ source reading, vector rasterization, PNG/JPEG/GIF/WebP
  decoding, symbolic recolouring, and the `data-hotspot-*` convention. `reticle`
  now has exactly one normal dependency edge in the workspace, and
  `tessera-launch-services` no longer carries the vector-source reader or
  `flate2`. The theme resolver stops advertising XPM, which had no decoder.

### Fixed

- **Full-colour SVG icons render with their authored colours.** The app and tray
  decoders swapped RGBA→BGRA inside the decode helper and swapped again at
  upload, cancelling out the conversion and uploading SVG art with red and blue
  exchanged. SVG icons now arrive as premultiplied BGRA8 at the single upload
  boundary.
- **PNG icons, cursors, Agent sprites, and tray pixmaps composite with correct
  edges.** They were uploaded as straight alpha to a renderer that samples
  premultiplied texels; transparent edges appeared too bright. Every decoded
  asset is now premultiplied before scaling and uploaded unchanged.
- **A closed transient surface no longer flashes back from the swapchain
  rotation.** The launcher, the app picker, and the dock's application menu
  remove themselves in one frame, and that frame only repaints the image it
  happened to acquire; the other images kept the surface until an unrelated
  repaint. Each now owns its vacated footprint for a bounded four-frame
  retirement window through the new `Chrome::damage_pending` seam (ADR-0227),
  which keeps repair frames arriving without pretending a removed surface is
  still animating. The launcher's close is localized to its panel band instead
  of repainting the output, and the control center clears its hover/reveal
  latches on close so a pointer resting on a control cannot keep the panel
  repainting forever after Escape.

## [0.0.94] - 2026-11-12

### Changed

- **Adopted Optics v0.0.79.** The pin moves to the release that renames the
  vector-document compiler from `svg` to `reticle` (Optics ADR-0161), makes
  `transit` a header-only C vocabulary with a pure Safe Rust binding and no
  `transit-sys` FFI crate (Optics ADR-0158), and consolidates every Rust binding
  under the `bindings/crates/` Cargo workspace (Optics ADR-0159). Tessera now
  depends on `reticle` / `reticle-sys`, drops the Transit rpath plumbing, and
  points its local Optics patch and API-verification manifest at the unified
  workspace paths. The SVG format contract, cursor/icon policy, and the
  `reticle` document API are unchanged; the change is in how Tessera names and
  links the compiler, not in what it renders.

## [0.0.93] - 2026-11-11

### Fixed

- **wayland/composite**: SHM damage is now repaired and uploaded in the
  surface-local coordinate space the protocol defines. The surface→buffer
  conversion applies the `wp_viewport` source origin, source extent, buffer
  scale, and the 8-way buffer transform; the compositor no longer applies the
  viewport scale a second time to output damage
  ([ADR-0230](docs/adr/0230-damage-is-surface-local-and-viewport-is-a-buffer-transfer-inverse.md)).
  This fixes fractional-scale clients repainting only a fraction of a changed
  region, cropped clients copying stale buffer rows into the snapshot, and the
  alternating-buffer rollback that survived the per-commit repair fix. A
  viewport, transform, or buffer-scale revision invalidates the frame's
  accumulated damage and repairs the snapshot from the whole new buffer.
- **damage**: A normalization overflow now answers the bounding box of the
  whole input set instead of dropping rectangles the decomposition had not
  visited yet.
- **damage**: `SurfacePixels`/`SurfaceDmabuf` now carry an explicit
  `damage_full` verdict instead of overloading an empty rectangle list
  ([ADR-0231](docs/adr/0231-surface-damage-carries-an-explicit-full-verdict.md)).
  A reported-but-clipped commit is a real no-op: the tracker emits no output
  damage and the SHM uploader consumes the generation without a full texture
  refresh.
- **observability**: Structured `tessera.damage.*` tracing events now carry the
  commit decision, geometry, mapped SHM boxes, explicit full reason, and upload
  mode. Every event is counter-shaped (`metric`, `count=1`) for a tracing/metrics
  layer; see `docs/dev/internals/observability.md`.

### Changed

- **compositor**: The per-image damage ledger now lives in Flux
  ([ADR-0229](docs/adr/0229-the-compositor-supplies-current-damage-flux-owns-the-image-ledger.md),
  Optics ADR-0155). Tessera supplies each frame's current delta and asks Flux for
  the exact repaint scope; the KMS damage hint comes from Flux's scanout ledger
  (including submitted-but-abandoned frames).
- **presentation**: A KMS `Busy` or flip timeout no longer forces
  `force_full_redraw`. Submission commits the rendered image and its epoch, so
  the retry reuses the same image and paints only the new damage. Damage that
  never reached submission (acquire timeout, direct-scanout rejection) is
  carried forward in `pending_damage` instead of collapsing to `Full`.
- **presentation**: Surface resize, VT resume, direct-scanout exit, and lost
  flips invalidate Flux's damage epochs; the next frame is full.
- **Adopted Optics v0.0.78.** The pin moves to the current Optics release and
  keeps the native frame-damage epoch ledger this compositor consumes (Optics
  ADR-0155), the pairwise-disjoint damage decomposition and bounded output
  dither behind it (Optics ADR-0154), and the Slang-first shader toolchain
  (Optics ADR-0156). Optics v0.0.78 adds the first RenderPlan slice, versioned
  DisplayList serialization, and immutable image snapshots upstream; Tessera
  does not consume those new APIs yet, so its runtime behavior is unchanged.
  The shader migration is build-time only for Tessera: building Optics from
  source requires `slangc` instead of `glslangValidator`, and CI installs the
  pinned Slang release. The `-sys` crates require the exact native `X.Y.Z`; the
  full pre-1.0 SONAME fails a stale library at load time instead of reading a
  mismatched descriptor layout.

## [0.0.92] - 2026-11-08

### Added
- **One in-process SVG compiler for every vector asset ([ADR-0222](docs/adr/0222-one-in-process-svg-compiler-for-every-vector-asset.md)).**
  Cursors, application icons, HUD symbols and tray icons are now all compiled by the
  Optics SVG library (`svg`) inside the process. `rsvg-convert` and the requirement
  that a host ship librsvg are gone from every asset path, and a cursor theme that
  ships only `cursors/<name>.svg` — the format the freedesktop specification
  names — now renders at the output's own scale with its own `data-hotspot-*`
  instead of silently falling back to the bundled theme for every shape.
  Pre-baked `<name>.png` sprites are still honoured as a theme's own override.
  The `wp_cursor_shape_device_v1` → XDG file-name table moved to
  `tessera_primitives::cursor_shape`, deleting the second verbatim copy and the
  duplicated `<svg>` attribute scanners in `agent_feedback.rs`.

- **Asynchronous direct scanout and `wp_tearing_control_v1` presentation ([ADR-0219](docs/adr/0219-asynchronous-direct-scanout-and-wp-tearing-control.md)).**
  Full-screen competitive 3D applications, games, and high-framerate simulations can now request asynchronous page flips (`DRM_MODE_PAGE_FLIP_ASYNC`) to minimize input latency and eliminate VSync queue delays and stutter.
  - The Wayland extension `wp_tearing_control_manager_v1` is advertised at version 1 as a stable/staging global.
  - Per-surface tearing hints (`Vsync`, `Async`) are double-buffered and latch strictly upon `wl_surface.commit`.
  - Tearing is strictly constrained to exclusive direct scanout (`[INV-ARCH-109]`): the compositor composite pass and shell chrome never tear.
  - Automatic hardware fallback (`[INV-ARCH-110]`): if the DRM driver or plane does not support `DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP` or rejects the async commit, presentation gracefully degrades to synchronized atomic VSync flip without dropping frames or failing commits.
- **The dock leads with the machine's own readings ([ADR-0218](docs/adr/0218-dock-reading-column-is-a-six-unit-bento-and-status-lives-on-the-dock.md)).**
  Charge, link state, and device state were reachable only by opening a full-screen panel, or by catching a transient reading that is gone in 2.6 seconds. Both answer "what just changed"; neither answers "what is it now", which is the question asked a dozen times a day. The dock — the only persistent chrome left, and already where the hand goes — grows a reading column.
  - The column sits across the bar's **thickness**, not along its length. The 74 px bar already has room for a plate as tall as a 56 px tile, so a second axis was paid for and unused. The thickness divides into six units; each reading spans `6 / n`; no reading may span fewer than two, so one, two, or three rows tile the plate exactly (`6`, `3 + 3`, `2 + 2 + 2`) and three is both the arithmetic ceiling (`6 / 2`) and the perceptual one. A separator is a hairline inside the shared boundary, never a grid unit — spending one would take 17% of the column and would make the three-row case need eight units.
  - The column costs **one constant span of length whatever it holds**, so a radio appearing never moves an icon: the bar's length stays a function of what the user pinned rather than of hardware inventory.
  - A reading is drawn only for a capability the machine reports (`wifi_enabled`/`bluetooth_enabled`/`battery` being `Some`), so a machine with none of the three resolves an empty column that reserves zero length and inserts no boundary gap — the same zero-footprint rule the single-workspace pager follows.
  - `ReadingTone` names the three states and both the glyph and the tone derive from it, because "Bluetooth on with nothing connected" and "Bluetooth off" must not draw the same mark. The battery is a proportional gauge rather than a printed percentage (illegible at 30 px, and an illegible number looks like information) and carries no threshold colour: thresholds are `[battery] warn_at` policy owned by the runtime, and a dock inventing its own would disagree with the alert that eventually fires.
  - `BentoCell`/`TileKind` — a one-dimensional cell vocabulary with a per-kind width function — is replaced by `StripCell`, an enum of the two cells that lead the bar (`Readings`, `WorkspacePager`). A reading column is not a span of a per-kind width; it is a grid whose span is constant and whose interior is computed, so `rest_width` was the wrong question for half the enum. `strip_length` remains the single arithmetic source the paint, the hit test, the rest-centre estimate, and the capture footprint all consume.
  - Pressing a reading is a **shortcut, not a control**: it emits `ChromeEvents::open_control_center`, drained into the new open-only `Shell::open_control_center`, so a press while the panel is already open cannot close the panel the user is looking at. The dock gains no toggle, no IPC, and no system action.

### Fixed
- **An idle focused text field stops paying full composites for a caret that never changes (Optics ADR-0151).** A focused caret used to be treated as a *level* — "a caret box is non-empty, so keep painting" — which is true for as long as any text widget holds focus. That made `lens_frame_needs_repaint` permanently true, so the frame loop repainted the whole chrome at the panel rate on a desktop whose only occupant of the output was a static document with a blinking caret; over a DRM session that is a composite and a commit per display interval, for pixels that only changed twice a second. The timing contract is now a *transition*:
  - The caret is a **phase** lens owns and advances by the frame delta, and the shell reads the two facts the host actually needs (`lens_caret_flip_pending`, `lens_caret_clock_live`) at the one place they are valid — between the build and the next `lens_begin` — rather than re-deriving a blink host-side. `lens-rs` stops at `Ui::caret_rect`, so the shell goes through the binding's documented `lens::sys` escape hatch for these two queries.
  - A **flip** (the phase changed against what a presented snapshot put on screen) is a frame owed a *paint*, and it reaches damage exactly like any other change — the compositor's assessment adds it to the chrome repaint predicate and the damage list localizes it to the caret's rect.
  - A **live clock** is not a paint request: it only keeps a low idle **tick** alive (`Shell::next_animation_deadline` → `idle_wait`), at 4/s, so the phase can keep advancing. The flip that lands on one of those ticks is what actually paints. Removing "caret exists" from `anim_pending` is what makes quiescence reachable for a focused field.
  - Reduced motion **disables** the blink (a blink is motion; "resolve in one frame" has no meaning for a repeating state). Re-enabling names the platform-convention period (`CARET_BLINK_PERIOD_S`), and a disabled clock arms no deadline at all.
  - Regression tests exercise the whole contract headlessly: a focused field ticks without owing a paint every frame, a flip is consumed by presentation (never by a build), a solid (reduced-motion) caret schedules no wakeup, and leaving reduced motion restores the clock.
- **A settled hover fade stops forever-repainting (Optics ADR-0152).** The control center's work-mode/session tooltip reveals decayed through `transit::approach`, which only ever approximates its target, so `interaction_anim_pending`'s `> 0.02` comparison stayed true for a value that was already visually settled — the panel kept the frame clock alive after a tooltip had fully appeared. Each reveal now snaps to its target once within an epsilon, so `anim_pending` (and therefore the loop) goes quiet exactly when the fade is done.
- **Element and group `opacity` now reaches the pixels.** The SVG compiler stored
  a shape's cascaded opacity and then painted every shape at the caller's global
  alpha, so a document asking for 50% painted at 100%. Regression-tested on the
  rasterized alpha.
- **Stroke width scales exactly once.** The painter multiplied a document's stroke
  width by the fit scale *and* handed it to a canvas transform that scaled it
  again, so a 1-unit stroke came out `scale²` device pixels wide — visible as
  fattened outlines on every icon drawn at a device scale other than 1.0.
  Regression-tested for effective width at four scales.
- **`.svgz` is actually decompressed.** `.svgz` was listed as a supported icon and
  cursor extension but the bytes went to the parser still gzipped, so every
  compressed theme asset silently fell back. Reads now pass through
  `tessera_launch_services::vector_source`, which gunzips by magic bytes under a
  bounded-expansion ceiling and is shared by the compositor and the shell.

- **A closing window now dissolves instead of switching off ([ADR-0220](docs/adr/0220-a-close-ghost-dissolves-separate-alpha-and-geometry-clocks-and-an-owned-handoff-frame.md)).** The 180 ms close ghost was invisible for most of its life and then vanished. Two independent defects, either one sufficient.
  - **The alpha rode the shrink's curve.** `WindowTransition` used one value — `progress_at` on `EaseInCubic`, i.e. `t³` — for both the rectangle and the opacity, as `1 - t³`. That is the right shape for a shrink and the wrong one for a fade: the ghost was still **88 % opaque at 80 % of its duration**, then dropped a quarter of its range inside the last two frames. Measured at 60 Hz the worst single-frame step was **0.37 of the full range** — a cut, not a fade. `opacity_at` now samples the un-eased timeline through the new `linear_progress_at` and each effect owns its curve: `Open` keeps `easing.apply`, `Close` uses `1 - smoothstep`, whose zero-slope endpoints leave the last rendered frame within 0.06 of transparent (worst step: 0.11). `progress_at` remains the *geometry* clock, and a close compresses it into the first `CLOSE_GEOMETRY_FRACTION` (0.8) of the timeline so the shrink lands at 144 ms while the alpha keeps falling for the remaining 36 ms (`[INV-ARCH-111]`).
  - **Nobody owned the frame after the ghost settled.** `settle_finished_transitions` retired the ghost, but the same iteration's damage pass only read the ghosts still *in flight*, so the rect the vanished ghost had been painting was no longer damage: the assessment returned `FrameDamage::None`, `transitions_pending` said the animation was over, and the loop was free to sleep with a snapshot of the closed window still composited on the desktop. `RetiredGhostDamage` records those rects (and the rects of ghosts evicted by the `MAX_CLOSING_FRAMES` bound, which are still painting at full strength), `transition_damage_rects` drains them into the next frame, and `transitions_pending` stays true until that hand-off is composed. The hand-off is one-shot by construction: draining empties the list, so it cannot re-arm itself and pin the loop (`[INV-ARCH-112]`).
  - **The hand-off frame stays localized.** `transitions_pending` also drove `base_full` in the damage assessment, so the hand-off frame was forced to a full-output composite and the rects it had just recorded were subsumed — the mechanism was dead on arrival. `live_transitions_pending` now names the narrower question ("is something *animating*", whose frame may move pixels outside any recorded rect) and the assessment keys `base_full` off that; `transitions_pending` remains "is any frame owed". Pinned by `a_settled_ghosts_handoff_is_localized_not_live`.
  - The retained frame, the one-sixteenth inset target, the duration, the eight-ghost bound, the never-reused ghost id, the dma-buf duplicate and the reduced-motion short-circuit are unchanged.
- **Idle chrome no longer keeps the frame clock, and hover damage is bounded by the component that owns it ([ADR-0217](docs/adr/0217-idle-chrome-does-not-keep-the-frame-clock-and-hover-damage-is-bounded-by-the-component-that-owns-it.md)).** Removing the analytic lens made every body a painted fill on the premise that a surface's per-frame price is proportional to its area. Three defects broke that rule from the other side — they made an *unpainted* frame expensive.
  - **A held-open window switcher never stopped animating.** Its eased card geometry was stored in the layout's integral `Rect`, so every frame quantised it and re-derived "still moving" from the quantised value. The blend resolved anything inside 0.75 px to the target, the next step landed on `target ± 1`, and the pair was a fixed point: `anim_pending` was true for as long as the switcher was open, and each of those frames was a full-output composite that re-sampled every card's live client buffer. The animation state is now floating point (`AnimCard`/`AnimRect`) and is quantised only where it is painted, so the curve converges and `moving` becomes false when it has actually finished.
  - **A pointer move over chrome repainted the whole output.** A pointer move has no pixel footprint of its own, so the damage assessment asked "does any component capture the pointer here?" and answered *full output* when it did. That is true for a bar and false for a surface that owns most of the screen, so crossing an open switcher, Pivot, or command panel was a full-screen composite per movement. `Chrome` gains `pointer_damage_regions` — the regions a move to a point can repaint, or `None` (still the default) when the component cannot bound its own reaction — and `Shell::pointer_damage_regions` collects them. The dock answers with the footprint it already publishes for its animations (except during a drag, which reaches outside it), the switcher with its panel band (plus the full output while its scrim is still fading), and Pivot with its panel band at maximum content height.
  - **The dock's 4 px resting capsule cast a 12 px ring.** The elevation halo is the body's silhouette pushed outward by the role's nominal blur, which is right for a 74 px bar and wrong for a pill: six times the capsule's own thickness on every side does not read as elevation beneath it, it reads as a dark painted edge around it. `materials::elevation_halo_for_body` caps the reach and the offset in proportion to the body's shorter edge, and takes the body's own corner radius, so a morphing surface casts the silhouette it is actually painting.
  - **A hit test over a magnified bar was not a function of the pointer.** Two neighbouring tiles magnify to the same size around the pointer, so a pointer between them is equidistant from both centres to within float noise; which tile won depended on which side the noise fell that frame, and it alternated. Because a hover *change* restarts the name bubble's dwell, the dwell restarted faster than it could expire — the bubble took 121 frames to fade in where its own dwell is 36. `hit_test_tiles` now takes the previous hit and lets the incumbent win every tie within `HIT_HYSTERESIS_PX`, which makes the answer a function of the pointer rather than of the noise. `a_pointer_between_two_equal_tiles_keeps_one_hover` parks the pointer at the exact midpoint and requires one acquisition; without the margin it reports seventeen.
  - **A raised popover is reachable, and the fix for the hover tie did not cost that.** The popover sits in the air gap above the bar, so a pointer travelling from a tile into it is inside no tile. `update_hover_surfaces` keeps the popover's owner as the hover while the pointer is inside the surface the popover owns — the bridge. An intermediate simplification toward "the hover is purely the hit-test answer" removed that fallback and made live previews vanish exactly as the user reached for them; the bridge and the hysteresis are independent requirements and both are pinned by tests now.
  - **A timer advanced in `render` never reached the clock that advances it.** The dock's dwell timer and its name-bubble fade were stepped inside `render`, and the "still waiting / still fading" term was an `|=` into `anim_active` in the same `render`. `Shell::prepare_frame` recomputes `anim_active` on every frame before the damage assessment reads it, so a bit set during the previous `render` is discarded before anything consumes it. The consequence was not a slow animation but a stopped one: the bubble is gated on `hover_elapsed >= TOOLTIP_DWELL`, and once the magnification wave settled nothing advanced `hover_elapsed`, so a pointer coming to rest on a tile never raised the bubble. Both now advance in the pre-pass; `render` reports one-shot changes through `scene_changed`, which the assessment drains after the frame is drawn. The window switcher's hover had the same unreachable `|=` and moved into `prepare` as well.
- **The compositor shed the mechanisms ADR-0213 deleted but left standing.** Flat chrome removed the analytic lens, and three remnants survived it — each one a contract with no consumer, which is the shape every future reader has to learn and every future change has to preserve.
  - **The offscreen composition DAG is gone.** `tessera-composite::composition_graph` was 1,474 lines of pass planning with eleven tests and no caller; ADR-0213 already listed the DAG as superseded. A planner nothing plans with is a second, unexercised model of the render pipeline.
  - **`AssessedFrameDamage` lost its second damage axis.** `backdrop_source` existed so a chrome hover could not invalidate a backdrop capture cache. There is no capture any more, so it was computed on every frame and read by nobody; its condition set (wallpaper animation, workspace signature, output revisions, switcher transitions) was duplicated in `base_full` and could silently drift from it.
  - **Direct scanout lost an unreachable rejection.** `live_scene_effect`/`samples_scene_effect` let chrome declare a scene-sampling effect. No component ever declared one, so the flag was `false` by construction and `LiveBackdropEffect` could never be produced — a documented rejection reason no frame could reach. `CompositionRequirements` is one field again.
  - **`prism` left the dependency graph.** The material library, its `-sys` crate, the local-override entries, the dependency-policy allow-list, and the Optics API-verification pin all went with it. `cargo` now reports no unused patch.
  - **`widgets/chip.rs` went with the HUD it served**, along with `widgets/datagrid.rs` and `widgets/tree.rs` — four-line re-export shims whose only consumer was a smoke test that constructed a widget and dropped it. The module-level `#![allow(dead_code)]` that hid them is gone too, so the compiler keeps answering the question.
  - **Dead contract surface removed**: `Chrome::launcher_active`/`prism_active` (zero callers), `DockMotion::anim_active` (written four times, read never — the live state is `Dock::anim_active`), `PowerMode::blanks_display`, `MockHostSystem::with_state`, `Message::CommandPanel` (aliased onto `ControlCenter`, never constructed), the dead `command_panel` catalog entries in both locales, and `control_center::render_corner_brackets`. The dock's tooltip fade now has one implementation instead of two that disagreed about whether a settled fade also clears its tile.
- **Names that outlived their mechanism.** `Radii::glass_panel` is `Radii::panel_lg` — same value, a name that describes the shape instead of a material chrome no longer has. The screenshot selector's `glass_radius` is `loupe_radius`. Comments across the dock, Pivot, the switcher, and the design tokens that described "analytic glass bodies", "glass rims", and a "backdrop pass" now describe what the code does.
- **The reference and the triage guide match the code again.** `docs/reference/config.md` documented five Pivot key-binding aliases (`prism`, `toggleprism`, `spotlight`, `launcher`, `togglelauncher`, `apps`) that the parser did not accept; the parser accepts them now, with a test that pins every documented alias. `[[gesture]]` and `[accessibility]` were missing from the top-level field table and `[accessibility]` had no section at all — both documented. The chrome triage guide's capture-ratio, blur-cache-key, and material-declaration rules described a compositor that no longer exists; the guide is rewritten against the current seams.
- **Four crates cited `ADR-0226`, which does not exist.** The flat-chrome decision is ADR-0213; the citations follow the record that actually exists.
- **Two READMEs had broken relative links** to the ADRs and how-to they cite.

### Changed
- **Adopted Optics v0.0.75.** The pinned bindings resolve the SVG compiler and the caret/damage APIs this release consumes, and the canonical `Cargo.lock` points at the tagged remote sources.

## [0.0.91] - 2026-11-05

### Added
- **Playback can be sent to a named audio output ([ADR-0215](docs/adr/0215-audio-output-selection-is-live-service-state.md)).**
  A machine with a headset connected, wired headphones plugged in, and built-in speakers exposed has several outputs, and the sound server's own policy chooses one — which is wrong exactly when the user wants the room to hear something. The sound slider's new chevron opens an output picker listing what the server reports (speakers, wired, HDMI, USB, Bluetooth) with the live default marked; selecting a row switches routing without disconnecting anything.
  - `SystemStatus` gains an additive `audio_outputs` inventory (`name`, `description`, `kind`, `is_default`) and `SystemAction` gains `SetAudioOutput { name }`. The handle is the server's stable `node.name`, never a node number, which is reassigned on every server restart (`[INV-AUDIO-1]`).
  - The disclosure appears only when there are at least two outputs: a host with no sound server has nothing to list, and a single output leaves nothing to choose. Switching raises a `SystemOsd` reading naming the output's own description, so the acknowledgement never shows a node name.
  - The inventory and its default marker come from one `pw-dump` parse per full probe; the cheap `/sys` pass reuses them through the new `ForkedStatus` record, so the picker cannot flicker between probes.
  - The default marker is the server's statement, not a cached click. The acknowledgement is raised when the probe *observes* the marker move, not when the switch is dispatched: the write is a spawn the compositor does not wait on, so a reading raised earlier could announce a move that never happened.
  - A name the last probe did not observe is refused before the write. Not a nicety: the sound server accepts an unresolvable name, exits 0, and WirePlumber *persists* it as the stored default — so a bad switch silently evicts the user's real preference instead of failing.
  - `tessera system status` lists the inventory and `tessera system audio-output <name>` applies the same switch, so scripts use the identity a human reads.
- **The microphone can be chosen, muted, and seen when it is live ([ADR-0216](docs/adr/0216-audio-subsystem-owns-both-directions-and-capture-is-a-privacy-reading.md)).**
  Playback had a picker; capture had nothing. A machine with a built-in array, a headset mic, and a webcam could not say which one applications should use, could not mute one, and could not say whether anything was listening at all — the one reading other desktops on the platform give.
  - `SystemStatus` gains the additive `audio_inputs` inventory (`name`, `description`, `kind`, `is_default`), `microphone_volume`, `microphone_muted`, and `microphone_active`; `SystemAction` gains `SetAudioInput { name }`, `SetMicrophoneVolume { level }`, and `ToggleMicrophoneMute`. Every field is `serde(default)`, so a peer that predates the feature needs no protocol bump, and an absent `microphone_active` reads as "not capturing" because absence is not evidence of capture.
  - The microphone mute is its own verb and its own control, never the playback fader's: silencing a microphone is a privacy action and must not be one misclick from silencing sound.
  - The three capture verbs bump the protocol to 33. The `SystemStatus` additions are additive everywhere, but a new variant of a tagged `SystemAction` enum is not: a server built before it cannot decode the request at all, so without the bump the first `SetAudioInput` against an older build would surface as a transport error instead of a clean handshake rejection.
  - The Quick Controls grid now scrolls. `MAIN_H` is clamped to the display, so adding the microphone row would otherwise have painted the last fader outside the panel body on a short output — a control present in code and unreachable by hand.
  - **The capture marker is an observation, not a promise.** `microphone_active` is true exactly when the sound server's own link graph feeds a capture stream from an `Audio/Source` node, so a browser tab, a recorder, and a sandboxed agent raise it identically. A sink-monitor link — recording a window *with sound* — is explicitly not a microphone capture, and neither is a stream node with no live link.
  - Audio becomes a subsystem (`crates/tessera/src/audio/`) rather than a corner of `host_system.rs`: one backend trait, one `pw-dump` parse seam tested against captured documents, and a mock with the real contract (an unknown name is refused, exactly one default per direction, a level write clears the mute). `ForkedStatus` carries the whole observation, and both probes copy it through one function, so the full and cheap passes cannot drift.
  - Volume is recovered from the node's cubed `channelVolumes` by cube root: reading the raw value would have shown a 65% fader as 27% and made the panel disagree with `wpctl` on every device.
  - The sound fader's chevron now opens a **Sound** page (capture banner, microphone fader, outputs, and inputs when there is a choice), and a dedicated microphone fader occupies its own Quick Controls row. `tessera system status` prints `microphone: <level> (<mute>; <idle|in use>)` plus both inventories, and `tessera system mic-mute`, `mic-volume`, and `audio-input` apply the same changes.
- **The Dock's reading section carries every reading the status band did.** Clock, charge and link state join the workspace pager. Each cell is only as wide as its own content, a machine with no battery keeps the cell's width so its neighbours do not shift, and a side dock carries none — a reading stacked along a vertical edge pushes the icons off the bar's centre.
- **The Dock's layout supports Bento cells, and the workspace pager is the first one.**
  A cell that carries a reading is not an icon, and the strip's length, centring, hover hit-test and magnification all walk the same eased-width vector, so a non-icon cell silently displaced every icon after it. One `strip_length` source now resolves the bar, and the four call sites that each re-derived the arithmetic read it. Reading cells lead the strip (status before targets), take the section gap at the boundary into the icons, and refuse magnification. The pager answers "which desktop am I on" where that question is actually asked.

### Changed
- **The control-center tray is a horizontal lane that pages, with an honest disabled end at each extreme ([ADR-0221](docs/adr/0221-the-control-center-tray-is-a-horizontal-paging-lane.md)).** ADR-0197's vertical bottom-left shelf fixed the scroll viewport but left the corner's long axis unused and answered overflow with a `+N` cell that opened a grid popover. That assessment priced paging correctly and weighed it against the wrong baseline.
  - The shelf is now a **one-row horizontal lane** from the left margin to the bottom band. Its capacity is a function of the anchor's *width* — `[INV-CHROME-02]` in force, now reading on the long axis — so on a 1080p output it has ~1,824 px of span against the ~908 px the vertical shelf could use before the profile chip. No constant caps it.
  - When the items exceed the lane the shelf **paginates**: one slot per chevron, `items_per_page = slots - 2`, `pages = ceil(items / items_per_page)`. `[INV-CHROME-03]` (no scroll viewport) survives verbatim — a page is a whole-number slice, never a fractional offset — and `[INV-CHROME-04]` ("overflow is disclosed, never hidden behind navigation") is **retired**, with the disclosure cell, its popover, `overflow_bounds`, `tray_overflow_open`, `tray_overflow_anchor`, its light-dismiss rule and its Escape rung deleted rather than defaulted.
  - **Both ends are real states.** `[INV-CHROME-07]` makes paging bounded and reversible: the resolver clamps the page index, so an item leaving can never strand the shelf on a page that no longer exists, and `has_previous`/`has_next` belong to the layout rather than to the renderer. An unreachable end is drawn dimmed and **inert** — same slot geometry, same hit target, no pressable — because a chevron that looks live and does nothing is worse than none, and a live pressable would also swallow a click meant to dismiss something else. The chevrons stay on every paged page, including a disabled one, so the lane keeps a constant length and the icons never slide under the pointer.
  - One pure resolver (`tray_shelf::shelf_layout` plus `page_slots`/`slot_rect`) feeds the paint, the pressable ids, the menu anchors and the click-away walk; a cell's rect is the resolved box when lens has one and the declared slot on the first frame. A page turn is applied after the frame, and a popover whose cell left the page is dismissed instead of floating over the wrong icon.
  - Two new localized strings (`tray_previous_page`, `tray_next_page`) label the chevrons for accessibility in both catalogs.
- **Adopted Optics v0.0.74.** Effects are deferred, so the compositor stops paying for work nothing samples, and the squircle takes its normal from the field it already evaluated.
  - `flux_blur_filter_apply` and `flux_shadow_filter_apply` now *register* a pass and return the output handle immediately; the body is built the first time something requires the pixels, and a pass nothing samples is pruned at submit without touching the GPU (Optics ADR-0147). An unconditional apply costs nothing when unused, so the hand-written guards the composite layer carried are gone.
  - `flux_frame_materialize_image` is the documented seam for a consumer that composes a deferred output into its own compute, and `flux_frame_plan_stats` reports registered/executed/pruned counts per frame, so pruning is observable rather than assumed. Both are pinned by `xtask optics --verify-api`.
  - `flux_sdf_squircle_sample` and `flux_sdf_squircle_gradient` return the field together with a unit normal from one shared evaluation (Optics ADR-0148), so a consumer stops differencing four field taps to invent one. The squircle corner is multiplication and `sqrt` instead of six `pow()` calls.
- **Chrome is painted, not sampled: the liquid-glass material model is removed ([ADR-0213](docs/adr/0213-flat-chrome-and-removal-of-the-status-hud.md)).**
  The analytic lens was the product's dominant steady-state GPU cost and most of its resident VRAM (ADR-0212 measured both), and it competed with the windows it floated over: refraction, rim light and adaptive tint all pull the eye to the surface that is supposed to be quiet. Every chrome body is now a flat painted fill with a hairline and a painted two-step elevation halo, so a surface's per-frame cost is proportional to its area rather than to a sampling radius.
  - `GlassRole`/`GlassStyle`/`GlassStyles`/`GlassFocus` become `SurfaceRole`/`SurfaceStyle`/`SurfaceStyles`/`SelectionStyles`; `glass_surface`/`glass_border` become `panel_surface`/`panel_border`; `hud_foreground` becomes `floating_foreground`.
  - `Chrome::backdrop_blur_sigma`, `backdrop_regions`, `liquid_glass_regions` and `backdrop_layers` are deleted. Components paint their own bodies instead of declaring a material the compositor drew behind them.
  - Two explicit declarations replace what the compositor used to infer: `paints_opaque_cover`/`cover_opacity` (whether everything beneath a full-output surface is elidable this frame) and `samples_scene_effect` (the soft window-shadow layer, the one remaining scene consumer). `CompositionRequirements::live_backdrop_effect` becomes `live_scene_effect`. A cover mid-fade now keeps the desktop drawn instead of holding its body at full strength and then vanishing in one frame.
  - The backdrop DAG planner and its capture-region algebra, the capture/material cache keys, the per-slot capture targets and composite slabs, the prism operator plumbing, the region-level adaptation pass and the `prism` dependency are deleted. `presentation.rs` loses 568 lines; 3049 lines leave `tessera` overall.
- **The display-only status HUD is removed ([ADR-0213](docs/adr/0213-flat-chrome-and-removal-of-the-status-hud.md)).**
  A passive strip that ate the top band of every window is not where readings earn their place. The component, its crate directory, its `[hud]` configuration table and the `chrome-hud` feature chain are gone; a stale `[hud]` table is now rejected as an unknown field rather than silently ignored. Transient corner chrome anchors to `SCREEN_CORNER_INSET` instead of to the band the chips occupied.
- **System readings are tiered, and only the last one is a barrier ([ADR-0214](docs/adr/0214-tiered-system-readings-and-a-barrier-only-at-the-end.md)).**
  Every configured `[battery] warn_at` threshold used to raise a full-screen modal that captured pointer and keyboard, so a drop from 20% stopped whatever was being typed.
  - A new transient `SystemOsd` carries level readings (battery, volume, brightness) and link readings (wireless, Bluetooth) for a couple of seconds above the Dock. It never takes the pointer or the keyboard, never stacks, and keeps no history.
  - Only the **lowest** threshold raises the `BatteryAlert` barrier, because that is the crossing after which the session ends. The shipped `warn_at = [20, 5]` therefore produces one reading at 20% and one barrier at 5%.
  - `Shell::localizer()` exposes the translation catalog so the composition root names readings the way chrome does instead of carrying a second copy of the strings.

### Fixed
- **Moving a volume fader on a muted device produced no sound and no clue.** Every desktop treats "set the volume" as "play at this volume", and the runtime optimistically cleared the mute in its own snapshot — but WirePlumber does not clear it: `wpctl set-volume` on a muted sink leaves it `[MUTED]`, measured on 0.5.14 for sinks and sources alike. The panel would have shown an unmuted fader over a silent machine. The level write now issues its own unmute as part of the same intent, the mock models the whole contract instead of the server's raw behaviour, and a volume *step* deliberately keeps the mute so an accidental media-key press cannot undo a chosen one.
- **The control center's "Back" button was hardcoded English on five pages.** Wi-Fi, Bluetooth, Cast, and the new Sound page each rendered a literal `"Back"` for both the visible label and the accessible name, while every neighbouring string on the same row came from the translation catalog — so a Chinese desktop showed one English word inside an otherwise translated page.
- **Switching the audio output wrote the preference and moved nothing.** The routing write targeted only `default.configured.audio.sink`, on the belief that WirePlumber re-elects the live default from it. It does not: measured against WirePlumber 0.5.14, a `default.configured.audio.sink` write — and the same call via `wpctl set-default <id>` — left the live `default.audio.sink` key and a running playback link exactly where they were for ten seconds. A user picking another output in the panel would have seen the row highlight nothing, heard no change, and had no error to explain it. The switch now writes both keys of the `default` metadata object, preference first and live default second, for the output and the input direction alike; the same measurement pins the pairing so a future "simplification" to one key fails a test rather than shipping silently.
- **Miracast `--audio-source system` recorded the microphone, not the desktop.** A sink is an output-direction PipeWire node, so `pw-record --target @DEFAULT_AUDIO_SINK@` linked the capture stream to the default *source*: casting with audio sent the room through the mic while the documentation promised the desktop's own playback. The capture stream now declares `stream.capture.sink=true`, which is what makes the target a monitor. Verified against a live graph — the link now lands on the sink — and pinned by a test, since the wrong behaviour is silent, plausible-looking, and privacy-relevant.
- **The Dock's resting capsule is no longer darker than either palette endpoint.** Palette colors are stored premultiplied, so interpolating them and repremultiplying through `Color::rgba` applied alpha twice. The morph now interpolates straight channels and repremultiplies once.
- **The Dock holds one distance from its screen edge in both states.** The expanded bar floated 12 px clear while the collapsed capsule tucked to 2 px to avoid reading as a stray hairline. The capsule is a real painted pill now, so both states hold `DOCK_EDGE_MARGIN`: the dock grows and shrinks in place instead of sliding toward the edge as it parks.
- **The collapsed reveal band still reaches the physical screen edge.** Unifying the edge offset made the flat 16 px corridor *shallower* than the capsule it owns once that capsule floats 12 px clear. The depth is now composed from the edge distance, the capsule body and the approach band, so throwing the pointer at the screen still summons the dock without aiming.
- **The Dock vetoes its own collapse during a gesture.** A drag, an open context menu, or a held press now hold the dock open past its idle timeout; previously a control that took the pointer outside the bar could be collapsed out from under the gesture. Hover is deliberately excluded so a parked pointer cannot hold the dock open forever.
- **The Dock's damage envelope covers its reading section.** It was derived from the icon tiles alone, so the leading reading section — which does not scale with the tile count — pushed the painted bar outside the region the compositor repaints. Four workspaces were enough to lose 87 px of the dock permanently.
- **System readings now have a producer.** `OsdKind` carried variants for volume, brightness, wireless and Bluetooth that nothing ever raised. Both `SystemAction` funnels report a reading after the action succeeds, against the value the machine reached.
- **A Dock build without `chrome-tray` compiles again.** The Agent sprite decoder's feature gating stopped at the module and not at its test; `tray_smoke` gained `required-features`; the control center's tests no longer import the dock's constants without the dock, and pin the band they mirror to the dock's real constants instead.

## [0.0.90] - 2026-11-04

### Changed
- **Adopted Optics v0.0.73.** A patch release pinning the regional-damage work Tessera already consumes, plus three correctness fixes that reach it through the shared bindings.
  - Regional damage now survives a node leaving the tree. `lensi_store_reap` detaches a departed node on the frame it stops being built but keeps its last-painted geometry for the leave grace window, so `damage_walk` could never reach it and never reported the band it vacated — worst for a **trailing** child, where no sibling moves in and nothing else in the frame covers those pixels. A closing dock menu whose row was the last in its column could therefore leave stale chrome on screen. Damage now sweeps the store's live list for `LENS_NODE_LEAVING` nodes (Optics ADR-0144).
  - A sub-rect pass no longer renders into a rotating swapchain. The output base pass requests a `renderArea` from `frame_damage_render_area` on every regional frame, which is correct for one persistent buffer but wrong for a swapchain: a partial pass advances only the acquired image, so each image accumulated a different patch set. Every damage rectangle Tessera hands Optics for a surface is now widened to a full pass, and the images stay identical by construction. Caller-owned `flux_image` targets — the offscreen stream path — still take partial passes, so capture localization is unchanged (Optics ADR-0144).
  - The Wayland host no longer aborts on the first presented frame. `feedback_listener` left `wp_presentation_feedback.sync_output` NULL and libwayland answers an unimplemented event with `wl_abort`; compositors send that event before every `presented`, so a session died as soon as presentation-time was bound. `data_source_listener` and `text_input_listener` gained the events their bound interface versions make dispatchable, so raising a bind version later cannot turn a working clipboard or IME into the same abort (Optics ADR-0145).
  - Composed layers advance in lockstep. The UI subsurface is now synchronized and both layers are recorded before being presented base-first, so one loop iteration commits once instead of twice. Tessera's own canvas backdrop under animated chrome no longer composes at twice the base layer's rate (Optics ADR-0146).

## [0.0.89] - 2026-11-03

### Fixed
- **Chrome damage is consumed as a list, and chrome footprints are measured instead of guessed ([ADR-0211](docs/adr/0211-regional-damage-is-consumed-as-a-list-and-chrome-footprints-are-measured.md)).** Repairs regional composition end to end and removes the correctness defect it had masked.
  - The shell forwards Lens's regional damage list verbatim. The `covers_full_display` band substitution (`INV-ARCH-98`) is retired: it existed to contain a Lens query that over-reported the whole display, and it then *discarded the middle of the screen* for genuine full-output changes. Accurate producer-side localization (Optics ADR-0143) removes the need for it.
  - `Shell::anim_damage_regions` is replaced by `Shell::chrome_damage_regions`, which answers for both triggers — in-flight animations and one-shot structural changes — in one query.
  - `ChromeEvents::scene_changed` reports a component mutating its own presentation structure (a dock tile's context menu opening or closing). `anim_pending` drives the frame clock and is not a change notification, so a popup that opened without animating previously rendered into the model and never into a frame; it was visible only on frames where an unrelated backdrop refresh widened the damage.
  - The dock's tile context menu is now part of `Dock::damage_region`; it was outside the render area and clipped away.
  - `chrome_intersects_render_area` answers from the measured union of every visible persistent decoration's `damage_region`, on both axes. The previous y-only test derived thresholds from `reserved`, which is a window-placement inset rather than a paint footprint, so a left- or right-docked bar reserved `left`/`right` and the predicate answered "no chrome here" and clipped it.
  - The status strip is repainted over its real extent. `HUD_BAND_HEIGHT` is the single pinned definition (`CHIP_TOP + HUD_HEIGHT`); the HUD's own `damage_region`, the runtime's clock-rollover tick, and the overlay-elision test previously each invented a different number (32, 32, 36) and all fell short of the chips' `[8, 40)` extent.
  - `set_settings`, `set_resource_stats`, and `set_interaction_domains` are equality-guarded. The host republishes all three every frame, so their unconditional dirty flag defeated the quiescent scene elision from `INV-ARCH-103`.
- **Overlay-elision dead code removed.** `chrome_intersects_render_area` computed and discarded `area.x`.
- **Logical-to-integer damage conversions round outward on both edges.** Flooring an origin while ceiling only an extent leaves the far edge short by the fractional part, so a band ending at 1042.2 reported 1042 and stranded a row. Fixed in the control center's band merge, the dock's popup accumulator, and the shell's region conversion.

### Changed
- **Adopted Optics v0.0.71 regional damage API, with no single-rect fallback.** `lens_damage_rects` is the only damage query; `lens_damage_rect` no longer exists, and `Ui::damage_rect` is gone from the Rust binding.
- **`Chrome::damage_region` is now `Chrome::damage_regions`, returning a list.** A component's painted output can touch unrelated areas at once (a dock strip and the menu above it, two annotated windows); folding them into one rectangle asks the host to repaint everything between them.
- **An empty region list means "nothing", `None` means "cannot localize".** The two are different claims and are never conflated: `None` still forces a full-output repaint.

## [0.0.88] - 2026-11-03

### Changed
- **Capacity-aware frame CPU allocation (ADR-0210).** The realtime frame loop now selects a full-capacity Performance Core from EAS capacity data instead of blindly taking the highest-numbered CPU, keeping it off both the IRQ core and Low-Power Island E-cores.
- **Persistent decoration damage containment (ADR-0210).** Unlocalized Lens root damage is clamped to the HUD and Dock bands when no immersive component is active, so chrome easing no longer forces full-output recomposition of client workspaces.
- **Off-screen damage discard discipline (ADR-0210).** Damage rectangles lying outside the framebuffer are discarded instead of degrading the whole frame to `Full`; only an invalid coordinate system triggers a full repaint.
- **Zero-copy strided SHM uploads (ADR-0210).** Incremental SHM damage uploads transfer directly from the strided client buffer via `update_region_strided`, removing the per-frame CPU staging copy.
- **Chrome overlay pass elision (ADR-0210).** The secondary stencil overlay pass is skipped when shell chrome does not intersect the output render area.
- **Quiescent scene rebuild elision (ADR-0210).** `prepare_frame` skips redundant scene builds when no input, animation, or model mutation touched shell chrome.
- **Commit-scoped frame callbacks and presentation feedback (ADR-0210).** `wl_surface.frame` callbacks and `wp_presentation.feedback` objects are now double-buffered surface state applied on commit, sharing a single `CLOCK_MONOTONIC` epoch with the presentation extension.
- **Adopt Optics v0.0.71.** Brings localized placed-band damage rects and dirty-band invalidation for Lens.

## [0.0.87] - 2026-11-03

### Added
- **Pre-baked hardware cursor assets (ADR-0207).** Shipped pre-rendered cursor theme bitmaps for `tessera-ai-dark` and `tessera-user-light`, eliminating runtime SVG rasterization and reducing compositor startup overhead.
- **In-tree desktop entry and INI parser (ADR-0209).** Added lightweight in-tree INI reader in `tessera-launch-services`, replacing external `rust-ini` dependency.

### Changed
- **Placement-mapped damage bounding (ADR-0203).** Replaced full-output repaints with placement-mapped damage rectangles across presentation and composite pipelines.
- **Compositor frame scheduling runqueue reservation (ADR-0204).** Dedicated frame scheduling runqueue reservation isolated from desktop worker tasks.
- **Byte-budgeted transient GPU resource pools (ADR-0205).** Transient GPU pools bounded by byte budgets rather than slot counts.
- **Pure compositor dependency hygiene and build parallelism (ADR-0206).** Pruned unused dependencies and optimized build profiles for parallel crate compilation.
- **Compositor D-Bus isolation (ADR-0207).** Decoupled compositor runtime from session D-Bus.
- **Backdrop graph warmup, revision caching, and slab quantization (ADR-0208).** Warmup pipeline initialization, content revision tracking, and quantized composite slabs.
- **In-tree dependency minimalism (ADR-0209).** Pruned auxiliary workspace dependencies.
- **Adopt Optics v0.0.70.** Compute pipeline prewarming and safe descriptor modernization across all workspace dependencies.

## [0.0.86] - 2026-11-02

### Changed
- **Toast chrome wakes only at window expiry deadline.** A toast notification strip is a static presentation with no fade animations; `anim_pending` now returns false rather than pumping redraws continuously at output refresh rate for three seconds. The compositor schedules a single wake at the oldest toast's deadline to dismiss the strip in one frame.
- **Uncaptured wheel damage bounding.** Wheel scrolling events inside a client window no longer trigger full compositor redraws of the output.
- **Dock motion and component deadline coordination.** Dock motion refinements and component animation deadline reporting.

## [0.0.85] - 2026-11-02

### Changed
- **Wireless worker publishes snapshots only when the daemon world moves.** The iwd backend's signal thread is now a dirty-flag setter (not a per-signal `GetManagedObjects` refetcher), and the worker's 250 ms cadence reads the backend only after a command or a signal-marked dirty flag. Idle windows do no D-Bus round-trips and no snapshot churn. Dead `request_refresh` API and `WirelessCommand::Refresh` removed.
- **Idle coordinator restart uses capped exponential backoff.** A `tessera-idle` binary that exits immediately (e.g. an incompatible `--mode` argument) is retried at 5s → 10s → 20s → … capped at 5 minutes instead of every 5 s forever, and a coordinator that survives 20 s resets the streak.
- **Decoupled documentation governance from agent configuration and canonized environment isolation ([ADR-0201](docs/adr/0201-decouple-documentation-governance-from-agent-configuration-and-canonize-sandbox-isolation.md)).**
  - Purified documentation taxonomy (`docs/dev/standards/documentation.md`): whitelisted only canonical project documentation files at repository root; classified developer agent directives (`AGENTS.md`) as user-maintained tooling surfaces decoupled from the documentation hierarchy.
  - Promoted test and state isolation rules to formal System Invariant `[INV-ARCH-87]` in `docs/dev/standards/architecture.md` and `docs/dev/standards/invariants.md`, requiring unit/integration tests and workspace tools to strictly isolate under ephemeral `tempfile::tempdir()` and bind ephemeral ports (`:0`) without touching `$HOME` or global state.
  - Amended [ADR-0170](docs/adr/0170-canonical-shell-preview-routing-and-workspace-debug-asset-topology.md) to replace backward citation of `AGENTS.md` with canonical invariant `[INV-ARCH-87]`.
  - Decoupled `AGENTS.md` from repository documentation and docgov directives, dedicating the file to user maintenance.

## [0.0.84] - 2026-11-01

### Added
- **Adopt Optics v0.0.66 with compound UI patterns, textedit submission, and cursor hint pipeline.**
  - Added first-class widget scaffolding in `tessera-shell::widgets` for Optics compound patterns: `DataGrid` (sortable and resizable tables), `TreeView` (hierarchical navigation), and `Menu` / `Menubar` (`MenuItem`, `MenubarItem`, `popup_menu`, `menubar`).
  - Integrated `lens::CursorHint` with the compositor's `wp_cursor_shape_device_v1` shape resolution (`ResizeNs`, `ResizeEw`, `Text`, `Pointer`), enabling automatic cursor shapes over chrome text inputs and interactive widgets.
  - Adopted `textfield_ex` across shell settings modules (`display`, `appearance`), adding Enter submission (`submitted`), Tab navigation (`tabbed`), and automatic focus selection.
  - Updated workspace Optics dependencies to `v0.0.66` across all 10 binding crates.
- **Unified desktop screen recording CLI and pipeline (`tessera-cast record`).** Added
  first-party screen recording capability to `tessera-cast`, sharing the exact same
  `ScreenCastSession` portal and PipeWire hardware-encoded capture substrate with Miracast
  casting. Supports recording physical monitors (`--mirror`) or clean isolated session-scoped
  virtual outputs (`--virtual`, ADR-0186) directly into MP4/MKV/TS video files.

### Changed
- **Unified compositor offscreen stream pipeline (`OffscreenStream`).** Converged
  parallel `WindowStream` (ADR-0127) and `VirtualOutputStream` (ADR-0186) implementations
  in `tessera-composite` into a unified `OffscreenStream` model. Eliminated duplicated
  offscreen drive loops, damage tracking, and SHM/DMABUF render passes into a single
  `drive_offscreen_streams` engine.

## [0.0.83] - 2026-10-31

### Added
- **Realtime compositor scheduling.** A new `tessera-sched` crate and a
  `[compositor]` config table protect the frame loop from CPU starvation under
  a saturating workload (a `cargo build`, a desktop scan). The frame thread is
  raised to `SCHED_FIFO`/`SCHED_RR` (falling back to negative `nice`), pinned to
  a dedicated logical CPU, and its memory is `mlockall`-ed. Background and
  frame-feeder threads are tagged and pinned off the frame core. A per-thread
  deadline watchdog logs frame stalls so a starved loop is never silent.
  Scheduling is on by default and degrades gracefully when the environment has
  no realtime privilege. See
  [Compositor Scheduling](docs/reference/config.md#compositor-scheduling).
- **Scheduling capability delegation for the systemd unit.** `tessera.service`
  now grants `LimitRTPRIO=50`, `LimitNICE=-15`, and `LimitMEMLOCK=infinity`, so
  the in-process realtime raise, negative-nice, and `mlockall` actually succeed
  under the shipped unit.
- **Bounded Vulkan frame acquisition (Optics integration).** Replaced the
  blocking 2-second `begin_frame` acquire with `begin_frame_timeout(1_000_000)` (1 ms),
  preventing GPU fence contention under heavy compile load from freezing the
  main event-loop thread. Combined with Vulkan hardware queue priority
  (`VK_QUEUE_GLOBAL_PRIORITY_HIGH_KHR`) in `../optics`, the GPU kernel
  scheduler prioritizes compositor presentation over compute workers.

## [0.0.82] - 2026-10-31

### Added
- **Opt-in Miracast audio.** The source can capture the default PipeWire sink
  monitor (or the default microphone), encode AAC-LC 48 kHz stereo with ffmpeg,
  and interleave it into the same MPEG2-TS/RTP flow as the video. The sink's AAC
  value is echoed in M5; the reference TV plays the audio. Configuration is
  `[cast] audio`, `audio_source`, and `audio_bitrate_kbps`; the CLI equivalent is
  `--audio`, `--audio-source`, and `--audio-bitrate`. The default is off because
  capturing system audio is a privacy decision. Audio PES groups eight AAC
  frames, PAT/PMT run at 100 ms, the media sender binds the advertised RTP
  server port, and RTCP SR/SDES is sent for A/V sync. See
  [Miracast Source](docs/explanation/miracast-source.md) and
  [Miracast Runbook](docs/dev/guides/runbooks/miracast.md).
- **Miracast documentation.** Added the technical architecture/protocol map and
  the case-based bring-up lessons and diagnostic playbook.

### Changed
- **Localized surface and window damage tracking.** Transitioning surfaces and
  window focus changes now emit localized physical damage rectangles with
  visual bounds (including shadow margins) rather than forcing full frame damage,
  improving multi-window composition throughput.
- **Quantized backdrop material cache keys.** Material factor keys in `BackdropMaterialKey`
  are quantized to fixed intervals, preventing cache misses caused by floating point drift.

### Removed
- **Purged obsolete UIP (Universal Interaction Protocol) subsystem.** Completely
  removed the orphaned `experiments/tessera-remote` prototype alongside its
  unconsumed server and authority subsystems (`tessera-authority::uip` and
  `tessera-wayland::server::uip`). Remote display and streaming are natively
  provided by `tessera-composite` offscreen virtual outputs (ADR-0186) and
  `tessera-cast` (ADR-0188, ADR-0192).
- **Removed obsolete Nix development flakes.** Removed `flake.nix` and `shell.nix`.

### Fixed
- **Screenshot window-picker desktop fallback.** Clicking empty desktop space in
  window screenshot mode picks the hovered output rather than whole-output capture.
- **Miracast now completes a real session and displays video.** The reference
  Skyworth A3F accepted the source-driven M1–M6 exchange, the sink's `SETUP`, the
  source's `Transport`/`Session` reply, and the sink's `PLAY`; the source
  delivered **300 frames / 4,784,680 bytes** at 720p30 and **the TV displayed the
  test pattern** (color bars, circles, squares). Three requirements are now part
  of the implementation: `wfd_trigger_method: SETUP` belongs in the **M5**
  parameter body (a separate source M7 is ignored), the `SETUP` 200 response must
  carry `Transport` with `server_port`, and the RTP sender must bind the P2P local
  address and the advertised `server_port` (an ephemeral source port produced no
  display). The `--trigger` flag and the "unverified trace" banner are removed;
  `[cast]` defaults to the validated 720p30 value and source opening. The
  `tessera-castd` control path reached `Streaming` against the same TV; desktop
  capture and the compositor UI click remain. Audio is opt-in and implemented;
  HDCP and UIBC remain unimplemented.
- **Miracast direction inverted.** Miracast makes the *source* the RTSP server:
  `tessera-cast cast`/`handshake` now bind the control port (7236 by default),
  advertise it, and wait for the sink to connect; the sink sends the first
  `OPTIONS`. The old source-dials-sink path, the `--host`/`--listen` flags, and
  the neighbour-table endpoint resolver are removed. A sink that advertises no
  control port is castable in this direction; the previous "no RTSP port"
  blocker rejected the ordinary case.
- **Inbound-firewall verdict.** `probe` reads only the live nftables/ufw ruleset
  as authoritative. When the live ruleset cannot be read it reports `unverified`
  without borrowing the persistent file's verdict; a definite live block still
  reports `BLOCKED` with the ingress rule to add. This prevented the persistent
  `/etc/nftables.conf` from producing a false blocker on a machine whose live
  ruleset admitted the TV.
- The control center no longer fabricates a cast session: `ConnectCast` refuses
  with the working CLI command instead of setting `connected`/`cast_streams`, and
  `DisconnectCast` no longer runs `pkill -f "tessera-cast cast"`. The Cast copy no
  longer claims AirPlay support, which no backend implements.
- **The cast service and its control-center projection.** `tessera-castd` owns
  discovery and sessions over a per-user Unix socket; the compositor supervises
  it and publishes its `CastStatus`. Connect/Stop use service-assigned sink and
  session ids, discovery is released when the Cast surface closes, starting a
  session waits for discovery to release the radio, and no code kills processes
  by name. A new `[cast]` config section (`video_formats`, `source`, `opening`,
  `fps`, ports, settle, timeout) replaces the temporary environment variable; it
  defaults to the hardware-validated 720p30 value, and an empty value refuses a
  session instead of inventing one. `tessera-cast doctor` reports the probe,
  firewall, and discovery evidence in one place and prints the exact next
  command.

## [0.0.81] - 2026-10-30

### Changed
- Redesigned Control Center Quick Controls into a cohesive 3-row tile + 3-row fader Bento grid
  with zero height overflow: Dark Mode and Do Not Disturb now render as high-density compact
  quick toggle tiles (1 column wide each) with dynamic label ellipsizing, side-by-side with
  an interactive expandable Cast tile.
- Upgraded the Cast surface into a first-class expandable connectivity card with real-time
  nearby display discovery (Miracast/WFD over iwd D-Bus), session status, and Connect/Disconnect
  controls matching Wi-Fi and Bluetooth parity (ADR-0188, ADR-0192).
- The collapsed autohide Dock capsule now hugs the screen edge instead of
  floating at the expanded bar's 12 px offset. A 4 px stadium suspended 12 px
  above the edge read as a stray artifact rather than the parked edge
  affordance, so the collapsed gap is now 2 px
  (`AUTOHIDE_HANDLE_EDGE_MARGIN`) and interpolates back to `DOCK_EDGE_MARGIN`
  on the same eased progress the body morphs on — the Dock *lifts* off the edge
  as it opens, and `reveal == 1.0` still lands exactly on
  `panel_rect_for` geometry. Both endpoints are reproduced exactly, so no
  frame of the morph jumps between two offsets.
  The change is visual only. `collapsed_reveal_corridor` now owns the
  pointer-reachable strip as an independent
  (`AUTOHIDE_HANDLE_APPROACH_BAND`) contract rather than as a consequence of
  the capsule's visual offset, so ADR-0146's dwell verification is unaffected
  by how close to the edge the capsule sits. The compositor capture footprint
  grows by the same tuck band, so no frame paints outside its own capture
  ([ADR-0198](docs/adr/0198-collapsed-dock-capsule-hugs-its-edge-behind-an-independent-reveal-corridor.md),
  ADR-0171, ADR-0180).

## [0.0.80] - 2026-10-29

### Added
- Adopted Optics `v0.0.62` and the compositor half of its display-locked
  presentation design (Optics ADR-0122): `tessera-wayland` now advertises
  `wp_presentation` and completes each `wp_presentation_feedback` from the
  frame that carries the surface's commit and reaches the display. A client
  learns the real refresh interval (`refresh`, derived from the output mode in
  millihertz) and the presentation timestamp on `CLOCK_MONOTONIC` with a
  monotonic presented-frame sequence; feedback for a surface that unmaps or is
  destroyed before its frame presents is `discarded`
  ([ADR-0196](docs/adr/0196-compositor-side-presentation-time-feedback.md),
  `INV-ARCH-84`, `INV-ARCH-85`). This is what lets an Optics host pace to a
  120/144 Hz panel instead of its fallback cadence ([INV-PACE-02]).
- Property-based tests for the IPC wire schema (`tessera-protocol`), covering
  capability-negotiation round-trips, scalar-DTO and tagged-enum JSON
  round-trips over the full integer range, and strict rejection of unknown
  enum tags. Adds `proptest` as a dev-dependency.

### Changed
- The control center's tray is now a **bottom-left shelf with overflow
  disclosure** instead of a left-middle scrolling column (ADR-0197). Its height
  is derived from the display and the dock's reserved band rather than capped by
  a constant, so capacity scales with the output — 9 / 10 / 16 / 23 slots at
  1280×720 / 1366×768 / 1920×1080 / 2560×1440, against a flat 7 before. Icons
  stack upward from the bottom edge, so a newly-registered item never displaces
  the icons already nearest the pointer.
  The tray's scroll viewport is gone ([INV-CHROME-03]): overflow is disclosed by
  a trailing `+N` cell that expands into a grid popover holding every hidden
  item ([INV-CHROME-04]), never hidden behind a scroll or a page turn. The
  scrollbar's reveal, its decay clock and its damage band are deleted with the
  interaction they served. Shelf geometry lives in
  `control_center::tray_shelf` as pure functions of `(anchor, item count)`, so
  slot capacity — not just the drawing — is unit-testable without a GPU
  ([INV-CHROME-05]). `[INV-CHROME-06]` records the occlusion rule the retired
  overlay plate violated: interactive chrome is never occluded by its own
  decoration.
- Paging was rejected with measurements rather than preference: the bottom-left
  corner is occupied by the dock, which stays visible during the modal and grows
  to 1638 px at 25 tiles (its left edge lands at 78 px on a 1280-wide output),
  and the horizontal lane beside the main panel is the *narrowest* axis on small
  displays — 3 cells at 720p. Paging would also have added permanent page-index
  state, reconciliation and popover re-anchoring to reach one icon beyond what a
  disclosure cell already offers. See ADR-0197's negative knowledge.
- Vtable admission in `tessera-wayland` is now derived from libwayland's own
  interface metadata instead of 88 hand-typed opcode counts. Every
  `*_interface_impl` struct is bound to its interface by `declare_vtables!`, and
  `checked_resource_create` refuses to hand a client an object whose advertised
  version would index past the end of its vtable. The former
  `assert_impl_opcode_count!` macro — and the 7 interfaces it never covered — is
  removed ([ADR-0193](docs/adr/0193-metadata-derived-vtable-admission.md),
  `INV-ARCH-50`), enforced by `cargo run -p xtask -- check-vtables`.
- The ADR registry is now verified mechanically by
  `cargo run -p xtask -- check-adrs`: unique and filename-consistent ids,
  mandatory frontmatter, resolvable supersession targets, index sync and
  ordering, and the resolution of every in-repo lineage link.
- The duplicated StatusNotifierItem render-thread pipeline in `tessera-shell`
  — icon upload, generation-tagged caching, and removal pruning — is
  consolidated into `crate::tray::TrayProjection`, shared by the HUD and the
  control center instead of maintained twice.
- The 3144-line `control_center/presentation.rs` is split by surface into a
  `presentation/` module tree — the painted canvas, clock, profile,
  notifications, quick controls, Wi-Fi, Bluetooth, tray, media, work-mode, and
  power pages each own their own file, with the platform clock formatting and
  the ADR-0140 power projection lifted out of the view layer.
- The monolithic 1014-line `Dock::render` function is decomposed into 7
  focused, cohesive subroutines (`handle_press_and_drag`,
  `step_magnification_wave`, `render_strip_content`,
  `handle_pointer_interactions`, `update_hover_surfaces`,
  `reanchor_app_menu`, `dismiss_expanded_autohide`), unlocking `self` from
  a whole-frame borrow and dropping `render` to ~300 lines of clear orchestration.
- The 807-line `surface_commit` state machine in `tessera-wayland` is decomposed
  into modular subroutines (`apply_committed_buffer`, `handle_toplevel_mapping`,
  and `update_surface_enter_leave_events`), shrinking the dispatch loop by 70%.
- Lock acquisition no longer panics on a poisoned mutex: all 234 production
  `.lock()`/`.read()`/`.write()` sites recover the guard
  (`unwrap_or_else(|e| e.into_inner())`), so one worker's panic cannot cascade
  across the compositor. The remaining production panic sites are ratcheted in
  `tooling/xtask/panic-baseline.toml` and can only shrink
  ([ADR-0195](docs/adr/0195-panic-discipline-and-poison-recovery.md),
  `INV-ARCH-51`), enforced by `cargo run -p xtask -- check-panics`.

### Fixed
- The control-center tray icons are interactive again. The hover/menu-open plate
  was a sibling `place()` overlay in the `Chrome` band drawn after the icon
  column; an ABS node occludes the flow widgets inside its subtree for
  hit-testing (Optics ADR-0060 — occlusion *is* the reversed hit-test order), so
  the plate swallowed every cell's own pressable response: no hover highlight,
  no left-click `Activate`, and no right-click dbusmenu popover. The plate is
  the cell pressable's own `bg`/`border` now, and
  `tray_cells_are_clickable_and_open_their_menu` pins the behaviour with a
  headless pointer sequence.
- Duplicate `ADR-0080` (two records sharing the id) is repaired: the superseded
  avatar record is renumbered to [ADR-0194](docs/adr/0194-avatar-crate-xdg-conformant-vrm-aware.md)
  with every reference updated. A dangling link in
  [ADR-0142](docs/adr/0142-layered-glass-backdrop-compositor.md) now points at
  ADR-0114.

## [0.0.79] - 2026-10-26

### Added
- `tessera-cast sink`: a scripted Wi-Fi Display **sink**, so the caster can be
  exercised end to end with no radio, GPU, or sink device
  (`cargo run -p tessera-cast -- sink --listen 127.0.0.1:7236`). It reports what
  the caster advertised, whether every reply echoed its `CSeq`, and whether the
  source sent its own `SETUP` trigger. The same two sides negotiate against each
  other over a socketpair inside `cargo test`, so the whole M1–M7 loop is
  verified in milliseconds — the hardware session is no longer the iteration loop.
- A source now keeps serving RTSP after the sink asks for a session (`Drain`):
  it answers up to a bounded number of further messages, stopping on EOF or
  silence, because a real sink still has its reply, `SETUP`, `PLAY` and
  `TEARDOWN` to send. Returning at the trigger was observed as a broken pipe on
  the sink's side. Silence after streaming has begun is reported as the session,
  not as a failure.
- `tessera-cast formats`: decodes a `wfd_video_formats` value into tokens with
  offset, hex and bit listings, annotating each position with the field name this
  build *assumes* — marked `declared (unverified)`. It is a check, not a
  constructor: the value round-trips byte-exactly, a token whose width disagrees
  with the declared field is reported as a layout mismatch rather than given that
  field's name, a token past the schema end is reported as unrecognised, and a
  `none` token is reported as a literal rather than a width mismatch. `FIELD_SCHEMA`
  is the single table to correct against a real sink (ADR-0192 §8).
- `tessera-cast` `wfd::formats`: a reversible, surface-validated token codec for
  `wfd_video_formats`. It accepts `none` both as a whole-value advertisement and as
  a per-token literal, because a real advertisement mixes hex fields with `none`
  fields; rejecting the latter would refuse a value a sink actually sent.
- `tessera-cast handshake`: connects to a sink's RTSP port, drives the WFD M1–M7
  exchange through the protocol core, and prints the full traced exchange. It is a
  diagnostic, not a caster — no media is sent, and it says so. The run is bounded
  three ways (socket timeout, overall deadline, message budget) and each bound
  reports a distinct outcome, so "the sink said nothing", "the sink closed", and
  "the sink talks without concluding" are not collapsed into one failure. The
  opening `OPTIONS` is traced as the source's, not the sink's.
- `tessera-cast` RTSP transport framing (`wfd::transport`): split reads, pipelined
  bursts, clean EOF versus a half-received reply, and a socket read timeout
  reported as a timeout rather than as `Resource temporarily unavailable`.
- `tessera-cast discover`: enables the P2P role, registers this machine as a Wi-Fi
  Display source, requests discovery, and lists nearby peers with the reason each
  is or is not castable. It restores the P2P switch and unregisters on exit, so a
  diagnostic leaves the radio as it found it. Verified against live iwd on the
  reference machine: enable, registration, and discovery all succeed, and peer
  enumeration reports "none" with exit `3` when no sink is in range.
- The iwd D-Bus contract, as the daemon actually behaves rather than as
  documented: `RegisterDisplayService(a{sv})` returns nothing,
  `UnregisterDisplayService()` takes no arguments, and unknown dictionary keys are
  rejected with `InvalidArguments` — `HasAudio` is refused whatever its type,
  while `Source`/`Sink`/`Port`/`HasUIBC`/`HasContentProtection` are accepted. The
  caster attempts the richer advertisement and degrades to `Source`/`Sink`/`Port`
  with a warning rather than failing (ADR-0192 §8).
- `tessera-cast` WFD source session and trace: a **permissive responder** driven
  by the sink (`wfd::session`) plus a two-directional message trace with hex
  dumps (`wfd::trace`). The responder echoes the request's `CSeq` for every
  method, tolerates out-of-order messages rather than enshrining a guessed
  M1–M7 script, answers an unknown method `501` instead of ignoring it,
  acknowledges an unknown trigger without acting on it, and fails closed rather
  than putting an unserializable parameter on the wire. WFD parameters
  (`wfd::parameters`) validate their surface form and refuse CR/LF/NUL, which
  would otherwise let a value forge a further parameter — a source that refuses
  HDCP could be made to look as if it negotiated it (ADR-0192 §7).
- `tessera-cast` protocol core (`src/wfd/`): RTSP framing with `text/parameters`
  bodies (RFC 2326), the Wi-Fi Display information element and subelement codec,
  RTP/H.264 payloads including FU-A fragmentation (RFC 6184), and MPEG2-TS
  muxing with PAT/PMT/PES/PCR (ISO/IEC 13818-1). These are pure byte
  transformations, proven by fixtures — including that a non-WFD vendor element
  is refused rather than misread, that unknown subelements and uninterpreted
  bits survive a round trip, and that a PTS's whole octets are not overwritten
  by marker bits (ADR-0192 §7).
- `tessera-cast`: the Miracast caster's stage-0 capability probe (ADR-0192,
  `[INV-ARCH-83]`). `tessera-cast probe` reports each half of casting separately
  — the radio (iwd's `p2p.ServiceManager` / `p2p.Device`) and the pipeline
  (VA-API H.264 `VAEntrypointEncSlice`, PipeWire socket, `ScreenCast` portal) —
  as observed, absent, or unverified, and exits `0`/`1`/`2` so the stage gate can
  branch on it. It is strictly read-only: it never enables a P2P adapter, starts
  a scan, or writes a property.
- A first-party Miracast caster as an out-of-process crate (ADR-0192): the
  reference configuration keeps iwd as the radio authority — with no
  NetworkManager and no `wpa_supplicant` — and the WFD session (RTSP M1–M7,
  MPEG2-TS/RTP, VA-API encode) is implemented by a portal client that holds no
  compositor scope. Stage 0 (radio + capability exchange against a real sink)
  gates every later stage. HDCP, audio, and UIBC are explicit non-goals for the
  first release.
- Measured evidence behind the radio decision: on the reference machine iwd
  exposes `net.connman.iwd.p2p.Device` and
  `net.connman.iwd.p2p.ServiceManager.RegisterDisplayService`, and VA-API offers
  `VAProfileH264High : VAEntrypointEncSlice`. ADR-0191's earlier claim that a
  Miracast-capable machine "must run NetworkManager with wpa_supplicant" was
  wrong and has been corrected.
- `tessera display --json` now has a contract test covering output class
  (`kind` omitted for external outputs, `"virtual"` for extend displays).
- `tessera display list` marks internal panels and `VIRTUAL-*` extend displays
  (`[internal]` / `[virtual]`), so a cast target is distinguishable from a
  physical monitor (ADR-0188). External outputs stay unmarked.
- Wireless no longer fabricates device state (ADR-0190, `[INV-ARCH-82]`):
  `WirelessBackend` gains `available()`, a production session with no wireless
  service uses an inert `UnavailableWirelessBackend` (never the fixture mock,
  matching the Bluetooth rule of ADR-0175), and the status reports
  `wifi_enabled = None` with no networks. Previously `spawn_auto` fell back to
  the mock's three fixture networks on machines without iwd.
- Suspending presentation (session lock, VT switch, or backend loss) now ends
  every live stream with `Event::StreamEnded` (ADR-0189, `[INV-ARCH-81]`).
  Previously streams merely stopped, so a mirror or cast retained the last
  pre-lock frame on the remote sink — and a physical mirror would have retained
  the lock UI. `OutputStreams::take_all` clears the registry on the suspension
  transition; a cast no longer survives a lock and must reconnect afterwards.
- Out-of-process casting/discovery service boundary and the control-center Cast
  status surface (ADR-0188, `[INV-ARCH-80]`): `SystemStatus` gains
  compositor-published `virtual_displays` and `cast_streams`, and the control
  center renders a read-only Cast tile from them. Discovery, pairing, and
  "start casting" stay out of process and are not yet wired, so the tile offers
  no control. The compositor-side contract is pinned by
  `portal_scope_covers_the_cast_contract`, which proves the identity-bound
  `atrium-portal` scope already carries the virtual-output + stream pair the
  portal's `ScreenCast` virtual source needs.
- Offscreen stream damage is now derived from each window/virtual-output
  stream's own surface tree via a per-stream `ClientDamageTracker`, mapped onto
  the target's pixels (`offscreen_damage_to_target`); offscreen streams no longer
  sample the physical desktop damage accumulator (ADR-0187, `[INV-ARCH-79]`).
- Session-scoped human-domain virtual extend outputs (`VIRTUAL-*`,
  `OutputKind::Virtual`), per-stream offscreen virtual-output rendering
  (`VirtualOutputStream`), in-place stream geometry renegotiation
  (`Request::StreamOutputRenegotiate`), output-bounded remote input
  (`Command::InjectOutputInput`), and `tessera display virtual
  create|resize|destroy` CLI commands (ADR-0186, IPC protocol 32,
  `[INV-ARCH-74]`–`[INV-ARCH-78]`).
- Adopted Optics `v0.0.61`.

### Fixed
- `server_new_creates_socket` no longer races on the shared runtime directory:
  it asserted that the socket *path* was absent after drop, but a server created
  concurrently in the same test binary may legitimately re-bind the same
  `wayland-N` name, so the assertion now compares `(dev, inode)` — the socket it
  actually bound is gone.
- Test isolation in the `tessera-env` conformance suite: its `EnvGuard` claimed
  nextest's process-per-test isolation, but under `cargo test` the tests run as
  threads of one process and raced on `XDG_RUNTIME_DIR`, intermittently failing
  `runtime_dir_accepts_an_absolute_path` with a sibling test's value. A
  process-wide lock now serializes every environment mutation and the restore in
  `Drop` — the invariant that `set_var` being `unsafe` in edition 2024 requires.

## [0.0.78] - 2026-10-24

### Changed
- Automatic output scale is integral (ADR-0184). The recommendation now picks
  the largest integer step in 1–4 whose logical density stays at or above
  105 PPI (internal) / 80 PPI (external), which yields 100% for ordinary
  panels and 200% for dense ones. Fractional automatic scales made every client without
  `wp_fractional_scale_v1` — GLFW, Xwayland, most games — render at
  `ceil(scale)` times the physical grid (1.78× the pixels at 150%, 2.56× at
  125%) and permanently disqualified those buffers from direct scanout. A
  configured fractional `[[output]] scale` is still honoured and now logs the
  concrete cost, including the integer multiplier legacy clients will use.
- Presentation ownership is resolved from physical coverage instead of the
  `xdg_toplevel.set_fullscreen` bit (ADR-0183). A visible, opaque window that
  covers an output owns its presentation, so the HUD/Dock stand down, the
  wallpaper suspends, and the frame becomes direct-scanout eligible even when
  the client emulates fullscreen by resizing (GLFW's Wayland backend, which is
  what most games ship). `SpaceUse::from_windows` is gone: the server resolves
  `Server::space_use()` once per frame and chrome consumes it as
  `ChromeUpdate::SpaceUse`.
- `crates/tessera-composite` no longer carries its own surface-extent and
  opacity rules; both delegate to `tessera_desktop::presentation::SurfacePresentation`,
  which the server uses for ownership resolution too.

### Fixed
- Corrected a duplicated, truncated paragraph at the end of ADR-0182.

## [0.0.77] - 2026-10-17

### Fixed
- Fullscreen and uncapped clients no longer have their frame rate throttled by
  the compositor. A `wl_buffer` superseded before any presented frame sampled it
  is released on that commit rather than deferred to the next vblank, so mailbox
  and `EGL_SWAP_INTERVAL=0` clients no longer block in `get_back_bo()`. Direct
  scanout now accepts an identity `wp_viewport` (fractional-scale clients) and a
  `wp_viewport` ARGB client's destination-space `opaque_region`; ARGB viewport
  blits honour the declared opaque region; direct-scanout client framebuffers are
  cached across swapchain rotations; occluded windows and an occluded wallpaper
  no longer record shadow, blur, or wallpaper GPU work under a fullscreen
  surface; the HUD/Dock stand-down lands on the same frame as a fullscreen
  configure; and pointer motion plus client-bound input no longer manufacture
  full-output composites (`ADR-0182`).

### Changed
- Documented the client buffer-release contract and client framebuffer caching in
  the [Rendering and KMS Plane Reference](docs/reference/rendering.md), and added
  [Fullscreen and Uncapped Client Frame-Pacing Triage](docs/dev/internals/investigations/fullscreen-frame-pacing.md)
  for attributing a low-frame-rate fullscreen client between the compositor, the
  Wayland buffer lifecycle, and the Optics deferred-import path.
- Propagated the `tessera-render` → `tessera-composite` rename (`ADR-0173`) through
  `docs/explanation/architecture.md`, `docs/explanation/agent-phase.md`, and the
  `tessera-platform` and `tessera-wayland` crate READMEs, and corrected stale
  documentation anchors and dead ADR links across `docs/`.
- Replaced the external `docgov` documentation-governance framework with a flat
  in-repo engineering standards suite under `docs/dev/standards/`
  (architecture, invariants, ADRs, RFCs, taxonomy, style, workflow, and
  postmortems). Removed `docs/governance/` and `.docgov.yml`/`.docgov.lock`, and
  rewrote `AGENTS.md` around the standard directives and the Optics
  cross-repository workflow.
- `docs/dev/standards/workflow.md` now routes code-to-doc synchronization to the
  repository's real gates: `cargo fmt`, `crate-ci/typos`, and the `xtask`
  `package-conformity`, `check-boundaries`, `check-bootstrap-admission`, and
  `check-motion` checks.
- Adopted Optics `v0.0.60` whose deferred dma-buf acquire transition recycles its
  graphics-family command pool instead of recreating it per import.

## [0.0.76] - 2026-10-16

### Added
- Canonical chrome pre-pass seam, occlusion-eliding base pass, and deferred-scanout frame ownership (ADR-0181):
  - `Chrome::prepare_frame` is the sole pre-pass seam; the `prepare_backdrop` compatibility alias is removed. `ScreenshotSelector`, `Dock`, `Hud`, and `Pivot` pre-passes now actually run, restoring region screenshot dragging/confirm (`截图不可用`) and Dock/Pivot frame-T geometry.
  - `Chrome::occludes_desktop` + `Shell::occludes_desktop()` skip the redundant base desktop pass when an opaque full-output chrome surface covers the scene and no desktop-scene consumer is live: declared backdrop/glass capture, the overview thumbnails, the interactive screenshot picker, the screenshot freeze, session lock, the window switcher, and live window previews.
  - KMS cursor plane has a single writer per frame: `cursor_plane_piggyback` is removed and the out-of-band cursor commit is gated on `!can_redraw()`, eliminating the `EBUSY` micro-retry loop that caused full-output tearing over modal chrome.
  - `DrmBackend::present` commits scanout before `frame.present()` and abandons the frame on failure (Optics `flux_frame_abandon`), so a rejected atomic flip retries on the same free backbuffer instead of a buffer under scanout.
  - `assess_frame_damage` treats a pending screenshot freeze capture as full damage.
  - `BackdropCacheKey` stores `capture_origin`/`capture_extent` unquantized, removing the residual `重影` from origin flooring and extent bucketing.
  - Dock: `Dock::resolve_strip_geometry` is the single layout source for the pre-pass and `render`; `Dock::apply_pending_order` runs in both pre-pass and `render`; hover popovers drain their damage across all swapchain slots.
- Adopted Optics `v0.0.59` with frame-slot abandonment (`flux_frame_abandon`) and region-clamped backdrop sampling (Optics ADR-0110).
- Backfilled governance frontmatter for ADR-0001 through ADR-0162, bringing the ADR frontmatter check to zero errors.

### Changed
- Normalized `rustfmt` across the workspace; `cargo fmt --all --check` is now clean.

## [0.0.75] - 2026-10-15

### Added
- Single-pass chrome fades, high-water backdrop allocation decoupling, and dock pre-pass coherence (ADR-0180): eliminates per-node offscreen pass explosion and mid-fade cache thrashing across shell components.
- Decoupled logical content extent from high-water bucketed GPU allocations in `BackdropGraphExecutor`, preventing double-image ghosting (`重影`) and eliminating attachment churn when regions shrink.
- Dock interaction resilience: unconditionally clears `collapse_pending` at rest to prevent post-obscurity expansion deadlocks, expands trigger corridor continuity during reveal springs, and unifies magnification spring advancement in pre-pass (`step_sizes_in_prepass`) with swapchain-wide hover damage draining.
- Adopted Optics `v0.0.58` with command-level premultiplied opacity, scissor-bounded offscreen layers, and glyph run batching (Optics ADR-0109).

## [0.0.74] - 2026-10-14

### Added
- Zero-redundancy presentation pipeline and localized geometry transition damage (ADR-0179): window flights (Genie minimize, restore, open, close) report exact bounding damage and no longer force full-screen backdrop invalidations when disjoined from chrome blur regions.
- Attachment and filter mask bucketing to 128-pixel boundaries (`[INV-ARCH-58]`): eliminates per-frame Vulkan image creations during dynamic geometric sweeps.
- Independent multi-window shadow isolation: `WindowShadowRenderer` manages dedicated `flux::ShadowFilter` instances and bucketed mask pools per window, preventing cross-window texture stomping and dangling output pointers.
- Sub-millisecond KMS atomic flip retry pacing (`[INV-ARCH-60]`): replaces the 16.6ms EBUSY backoff penalty with 1ms micro-retries to eliminate dropped refresh intervals during cursor/plane contention.
- Adopted Optics `v0.0.56` with motion sub-stepping integration (`transit_spring_advance_substep`) and extent bucketing helpers across shell components.

## [0.0.73] - 2026-10-02

### Added
- Adopted Optics `v0.0.54` across workspace manifests and canonical lockfile, consuming upstream `transit::smoothstep` motion easing in shell widgets (ADR-0178).
- Dock transit spring unification and anti-oscillation latch (ADR-0177): unifies dock magnification and layout animation on `transit` springs with zero oscillation.
- Codified cross-repository engineering architecture in `docs/dev/cross-repository-development.md`, establishing the Atomic Promotion Protocol, tracked pre-commit hook defenses, and `xtask optics --set <TAG>` automation.

## [0.0.72] - 2026-09-29

### Added
- Bluetooth parity with Wi-Fi (ADR-0175): a daemon-neutral Bluetooth subsystem with a BlueZ (`org.bluez`) bridge and a deterministic mock; the Control Center's Bluetooth tile expands into a device list with scan, pair, connect, disconnect, and forget; the HUD shows a themed on/off glyph plus the connected peripheral's name.

### Changed
- Retired the Control Center's 16σ backdrop blur and scrim cover in favour of the panel's own painted canvas (ADR-0176): the reveal is a bounded, paint-only fade on a `transit` spring, and the settled canvas drains the swapchain ring before the chrome layer is released (`[INV-ARCH-52]`–`[INV-ARCH-54]`). `BackdropCover` is removed; the security dialogs and app picker keep `modal_scrim_backdrop`.
- Keyboard backlight granularity now comes from the hardware (ADR-0168 amendment): `SystemStatus` gains `kbd_brightness_levels`, probed as `max_brightness + 1`, so the tiered selector renders the device's real rungs and the documented four-rung ladder is confined to the stepping action's fallback. The indicator spring is retuned under-damped so the highlight actually settles with a bounce.
- The HUD status row now groups its cells: the gutter between cells widened from 2px to 10px while the icon↔label gap inside a cell stays tight, so network, Bluetooth, speaker, and battery read as distinct groups.

## [0.0.71] - 2026-09-28

### Changed
- Adopted Optics `transit` as the single motion vocabulary across shell chrome (ADR-0139, ADR-0172, ADR-0174): every continuous scalar update delegates to `transit`, and reduced motion is carried by the library's per-call flag instead of hand-written snaps.
- Renamed `tessera-render` to `tessera-composite` (ADR-0173) across the workspace, manifest, and dependency policy.
- Pinned and promoted Optics to `v0.0.53`, which adds an explicit `reduced_motion` flag to every `transit` advance entry point.

### Added
- `cargo xtask check-motion` enforces the chrome zero-math invariant (`INV-ARCH-49`): no `.exp()` integrators outside the `widgets::motion` seam.

### Fixed
- Propagate the `transit` runtime-library path from terminal binaries and the shell test harness so the loader selects the local Optics build instead of a stale system `libtransit`.
- Restored the keyboard-backlight binding in the lightweight system probe and removed dead code left by the refactor.

## [0.0.70] - 2026-09-28

### Fixed
- Fixed Control Center 2D Bento Grid layout drift by enclosing it within an explicit placed surface container (ADR-0171).
- Synchronized Dock animation stepping into the pre-pass to prevent swapchain ring dirty-rect leaking and post-settle flickering (ADR-0171).

## [0.0.69] - 2026-09-28

### Fixed
- Forward-compatible `DesktopPreferences` deserialization with default accessibility configuration.

## [0.0.68] - 2026-09-28

### Added
- Canonical shell preview routing and workspace debug asset topology (ADR-0170):
  - Added `pivot` (with `launcher` and `spotlight` aliases) to `TESSERA_PREVIEW` sandbox routing.
  - Relocated persona debug assets from `crates/tessera-shell/persona-debug-assets/` to workspace-level `assets/debug/persona/`.
  - Added runtime `TESSERA_AVATAR_DEBUG_DIR` and `TESSERA_COLOR_SCHEME` (`TESSERA_THEME`) environment overrides.
- Standardized wireless lifecycle, host system backend, and control center bento grid (ADR-0167, ADR-0168, ADR-0169):
  - Standardized wireless known network management, secure credential handling, and profile autonomy in `tessera-desktop` and `tessera`.
  - Introduced hardware-agnostic keyboard backlight subsystem and standardized host system controls.
  - Unified Control Center quick controls on Optics native 2D Bento grid layout and integrated MPRIS media control surface.

### Changed
- Promoted and adapted Optics v0.0.52 monorepo identity unification (ADR-0106):
  - Migrated glTF/VRM scene rendering and motion playback dependency from `flux-scene-graph` / `flux-scene-graph-sys` to `vista` / `vista-sys`.
  - Re-emitted native link search and rpath flags for `DEP_VISTA_RPATHS` across `tessera`, `tessera-lock`, `tessera-shell`, and `tessera-wallpaper`.
  - Synchronized workspace dependencies, `.cargo/optics-local.toml`, CI workflow, and dependency policy boundaries to `v0.0.52`.
  - Calibrated glass panel border metrics and contact AO / ambient Fresnel sheen in `tessera-design`.

## [0.0.67] - 2026-09-26

### Added
- Decoupled native accessibility architecture across compositor and Optics (ADR-0166):
  - Defined transport-neutral semantic UI primitives (`AccessibleRole`, `AccessibleNode`, `AccessibleState`, `SemanticTreeUpdate`) and Daltonism correction matrices in `tessera-primitives`.
  - Added first-class `[accessibility]` configuration table in `tessera-config` and `DesktopPreferences.accessibility` in `tessera-desktop`.
  - Implemented kernel peer authentication (`SO_PEERCRED` / `pidfd`) in `tessera-shell` to verify caller identity and prevent unauthenticated A11y eavesdropping.
  - Implemented credential redaction (`Role::PasswordText`) and action focus barriers in `tessera-shell` AT-SPI D-Bus adapter.
  - Added native `AccessibilityModule` to System Settings with English and Simplified Chinese localization in `tessera-i18n`.
  - Implemented physical keyboard accessibility filters (Sticky Keys, Slow Keys, Bounce Keys) in `tessera-wayland` input pipeline.


## [0.0.66] - 2026-09-25

### Changed
- Purify compositor boundary and decouple application accessibility (ADR-0165):
  - Retired and deleted `tessera-atspi` sidecar package; external tools and agents connect directly to the standard freedesktop AT-SPI D-Bus bus (`org.a11y.Bus`).
  - Purged in-compositor application accessibility tree validation, tree registry, and long-polling action broker from `tessera-desktop`, `tessera-wayland`, `tessera-protocol`, and `tessera`.
  - Streamlined `tessera-authority` observation leases and `tessera-mcp` automation around macroscopic window topology, zero-copy visual frame capture, and window-scoped physical input mediation (`SyntheticInputAction`).
- Workspace consolidation and legacy pruning (ADR-0164):
  - Retired `tessera-semantic` and simplified actor observation leases to compositor-owned window topology.
  - Retired `tessera-tray` and consolidated the SNI system tray service into `tessera-shell::tray`.
  - Renamed `tessera-bootstrap` to `tessera-env` for process runtime environment and observability initialization.
  - Thoroughly modernized codebase comments, module docs, and repository architecture guides to prevent concept drift and eliminate references to legacy micro-crates.
  - Consolidated integration test suites across `tessera-cli`, `tessera-launch-services`, and `tessera-shell`.
  - Cleaned up Cargo workspace manifest ghost comments and stale dependencies.

## [0.0.65] - 2026-09-24

### Changed
- Universal domain pruning and primitives canonization (ADR-0164):
  - Consolidated `tessera-types` and `tessera-scene` into foundational, zero-dependency `tessera-primitives`.
  - Renamed and elevated `tessera-apps` to `tessera-launch-services`.
  - Completely eradicated legacy facades and migrated all 124 workspace callers natively to the canonized crates.
- Decoupled backdrop blur cache and continuous chrome fade (ADR-0163):
  - Added slot-level blur output borrowing (`flux_blur_filter_current`) in Optics `v0.0.48` and reused blurred scene captures across material-only recompute frames, dropping per-frame GPU time from >15ms to ~0.2ms.
  - Eliminated discrete 8-step quantization (`stepped_fade`) from `BackdropCover`, restoring full-rate (60/120/144 FPS) continuous optical fade.
  - Fixed 1-frame animation phase lag in Control Center by advancing animation clocks in `Chrome::prepare_backdrop`.
  - Localized tooltip damage footprints to cluster anchor bands.
- Bumped Optics dependencies to `v0.0.48`.

## [0.0.64] - 2026-09-23

### Fixed
- Control Center frame pacing and per-frame CPU. With a persona VRM avatar
  configured, the panel never idled: the animated portrait kept `anim_pending`
  true every frame and the panel reported its entire animation footprint as the
  whole display, so each avatar frame forced a full-output composite. The panel
  now localizes its animated damage to the exact band it moves (profile block,
  tray column, notification stream, work-mode control) and reports the reveal
  and tooltip transitions — which paint outside those bands — as a
  conservative full repaint, matching the contract the compositor's partial
  repaint path relies on.
- Optics world-matrix propagation for skinned scene graphs (`sg_update_worlds`)
  recomputed every node's world matrix `node_count` times per animated frame to
  converge a not-topologically-sorted glTF node array — O(n²) matrix multiplies
  per frame. A 117-node VRM avatar cost ~0.11 ms of every panel frame and grew
  quadratically with rig size (600 nodes: ~5.4 ms). The nodes are now walked in
  one parents-before-children order computed once from the immutable parent
  links (with an allocation-failure fallback and cycle safety), making the
  update linear: ~0.006 ms for the 117-node avatar (≈20× faster) and a speedup
  that scales with node count (≈65× at 600 nodes).

## [0.0.63] - 2026-09-22

### Added
- Upgraded Optics dependencies to `v0.0.45` (ADR-0100 pure water-droplet liquid glass optics with 3D meniscus dual-rim lighting and ADR-0101 physical sampling governor with bounded material dispatch).
- Added desktop wallpaper configuration support in Control Center System Settings (`Appearance` module) with Image, 3D, Video, and Parallax modes, atomic configuration persistence, and live runtime reload.
- Redesigned Control Center Quick Controls into a modern macOS-inspired layout with responsive horizontal Display and Sound faders, integrated speaker mute toggle, and quick toggles for Wi-Fi, Bluetooth, Do Not Disturb, and Dark Mode.
- Scheme-aware Dock visual styling: separate high-contrast indicator dots, subtle dividers, and light-pearl glass accents in Light mode alongside dark smoke glass styling in Dark mode.

### Fixed
- Fixed Control Center navigation rail layout overflow where long titles (such as "Power Management") clipped past the selection capsule edge.
- Replaced incorrect Control Center sidebar icons with dedicated high-fidelity system icons (Monitor for Display, Battery Charging for Power, Image for Appearance, and Layout for Dock).
- Optimized Control Center animation rendering and backdrop cache behavior, eliminating frame stutter caused by continuous multi-pass full-screen blur recomputation during open/close transitions.
- Throttled volume and brightness subprocess spawning during rapid slider dragging to prevent compositor render loop latency.

## [0.0.62] - 2026-09-18

### Added
- Upgraded Optics dependencies to `v0.0.44`.

## [0.0.61] - 2026-09-17

### Added
- Upgraded Optics dependencies to `v0.0.43`.
- Adopted clean-break workspace architecture with flat `crates/` package layout (ADR-0158..ADR-0161):
  - Consolidated display server engine lifecycle and GPU resources directly into composition root `crates/tessera`.
  - Partitioned workspace packages along explicit capability boundaries: `tessera-apps`, `tessera-platform`, `tessera-wayland`, `tessera-render`, `tessera-authority`, `tessera-audit`, `tessera-desktop`, `tessera-scene`, and `tessera-types`.

### Fixed
- Fixed window feedback z-ordering by interleaving modal feedback passes with the window surface tree during rendering.
- Fixed compositor drag-and-drop drop event delivery order to send `wl_data_device.drop` before ending the drag source loop.

## [0.0.60] - 2026-09-14

### Added
- Consolidated application discovery and search into **Pivot** (`crates/chrome/tessera-pivot`), the unified system intent and action surface (ADR-0151). Pivot eliminates artificial modal splits in favor of a single progressive-disclosure interface: empty query displays categorical application pills and navigable tiles, while typing immediately collapses into a ranked dispatch list.
- Expanded Pivot beyond applications to serve as the compositor's intent cockpit:
  - **Live Window Switcher**: Search and bring-to-front active windows across workspaces by window title or class.
  - **System Command Palette**: Instant execution for `lock`, `screenshot`, `suspend`, `restart`, and `poweroff`.
  - **Inline Calculator**: Built-in zero-dependency arithmetic evaluator (`+`, `-`, `*`, `/`, `^`, `%`, `()`) with one-click clipboard copy.
  - **AI Agent Gateway**: Seamless natural-language prompt dispatch to `tessera-agent-broker`.
  - **Action Badges**: Selected rows display contextual return hints (`↵ Open`, `↵ Focus`, `↵ Switch`, `↵ Run`, `↵ Copy`, `↵ Ask Agent`).
  - **Full i18n Integration**: Integrated category pills and messages with `tessera-i18n` for complete English / Simplified Chinese localization.
- Unified interaction grab architecture and comprehensive drag subsystem (ADR-0154):
  - **Touch Drag-and-Drop Dual-Origin Parity**: Extended `wl_data_device.start_drag` to accept matching serials from `wl_touch.down` on equal footing with pointer buttons. Touch motions, releases, and cancellations now drive the complete DnD state machine and drag icon overlays across all clients.
  - **`xdg-toplevel-drag-v1` Protocol Support**: Implemented modern tab-detach and window-dragging protocol extension (`xdg_toplevel_drag_manager_v1`), allowing browser tabs and terminal sessions to be smoothly torn off into floating toplevel windows while excluding the dragged window from drop target hit-testing.

### Removed
- Removed the legacy 1,900-line full-screen `Launcher` (Launchpad) grid from `tessera-shell` and deprecated the `tessera-prism` crate, eliminating redundant modal chrome mutual-exclusion locks and duplicate GPU backdrop passes.

### Changed
- Redesigned bundled cursors into dual-track standard XDG vector cursor themes:
  `tessera-user-light` / `tessera-user-dark` for physical human seats, and
  `tessera-ai-light` / `tessera-ai-dark` for Agent Interaction Domains (ADR-0150).
  Both families provide full 36+ standard XDG shape coverage and aliases with
  distinct geometric silhouettes, eliminating legacy bespoke mouse sprites and
  unifying rasterization under `CursorCache`.
- Replaced skeuomorphic mouse feedback with minimal geometric click ripples and
  added an observability-first Keycast HUD in the mirror window's bottom-right
  corner for transient Agent keystroke visualization with smooth fade animations (ADR-0152).
- Extended synthetic input with continuous `PointerButton` (for drag-and-drop,
  text range selection, and slider manipulation) and `Key` primitives, lifting
  residual modifier restrictions to support modifier chording like `Ctrl+Click` (ADR-0153).

## [0.0.59] - 2026-09-12

### Fixed
- Right-click application context menus and popovers now follow the active dark/light appearance. Previously `popover_surface` was fixed to a translucent white wash in both themes, washing out white text in the dark appearance and creating poor contrast. `popover_surface` and `popover_border` now dynamically follow the scheme — deep translucent slate with crisp white font in dark mode and light frosted glass with dark ink in light mode. Dock magnification also stays anchored to the originating tile while hovering its live window previews.
- Immersive modal chrome no longer leaves a gray plate behind at the end of its close animation. The full-screen frost cover had no fade channel: while the command panel, launcher, or prism spotlight faded its painted content out through the lens opacity switch, the frosted backdrop sheet underneath stayed at full strength and then vanished in a single frame at teardown. `BackdropRegion` now carries an `opacity` that rides the surface's reveal, and the compositor passes it — with the declared scrim wash — into prism's layered-backdrop material, which already supported it. The cover therefore drains toward the live desktop in step with the content, and because the fade is material rather than capture geometry, it recomposites over the still-valid scene capture without re-rendering clients or re-blurring the desktop; the blur radius stays constant for the whole fade.
- Refined liquid glass presentation across shell surfaces: HUD status chips and the Dock now pin plate polarity (smoke in dark appearance, pearl in light appearance) and carry calibrated interior frost diffusion and G2 continuous squircle curvature, eliminating transparent hole artifacts, zebra striping, and harsh boundary splits.

### Changed
- Screenshots use lossless PNG Fast+Paeth filtering and omit the alpha channel
  only when every pixel is fully opaque. Physical resolution and transparent
  pixel colors are preserved; clipboard and saved files share the same PNG.
- Activation now operates on transient trees (ADR-0148): selecting a suspended window in the switcher, dock, overview, or shell window list lands keyboard focus on the modal that is blocking it (with an attention pulse) instead of a window whose input is suspended, and the cross-client portal prompter (FileChooser and friends, wired over `zxdg_importer_v2`) no longer appears as its own switcher card — it is reached through the requesting app's card, so a picker can no longer be left hidden behind its parent after switching away and back. Pointer and touch press paths now share one landing predicate with the keyboard entry points. Agent synthetic input deliberately keeps addressing exactly its granted window.
- Renamed the modal command panel crate to `tessera-control-center` and updated documentation and configuration references.
- Upgraded Optics dependencies to `v0.0.41`.

## [0.0.58] - 2026-09-07

### Changed
- Extracted the presentation-domain value layer — damage assessment, the capture-stream registry and GPU transport, backdrop region algebra, the redraw scheduler, and direct-scanout policy — into the new api-tier crate `tessera-presentation`, behind the `SurfaceDamageFrame` and `StreamPainter` ports; the compositor binary shrinks by roughly 2.4k lines.
- Pinned the workspace toolchain to 1.97.1, reformatted the workspace with rustfmt 1.9, and cleared the clippy debt the floating toolchain had accumulated.

### Removed
- `scripts/optics-release-ref.sh`; the xtask `optics` task is the single Optics-tag checker.

## [0.0.57] - 2026-09-06

### Added
- Implemented pointer dwell intent threshold (`autohide_dwell`) and dynamic body hit testing for the autohide dock to eliminate accidental triggers and cursor trapping (ADR-0146).

### Changed
- Refined dock retreat dismiss timeout to snappy 0.15s and reduced default autohide inactivity timeout to 0.50s.

## [0.0.56] - 2026-09-05

### Added
- Handled `org.freedesktop.login1.Session.Lock` signal in `tessera-idle` to immediately require a secure session lock upon system lock requests.

### Changed
- Updated portal documentation to reflect native support for all 17 portal interfaces in `xdg-desktop-portal-atrium` without external fallback dependencies.

## [0.0.55] - 2026-09-05

### Added
- Persistent compositor-owned dock state storage in `$XDG_STATE_HOME/tessera/dock_state.json` via `DockStateStore`.

### Changed
- Decoupled dock pins and position persistence from `tessera.toml`.
- Mutually excluded active immersive and modal surfaces (Launcher, Prism, Command Panel, Overview) to prevent simultaneous modal capture.
- Unified full-screen modal scrim and backdrop depth-of-field blur via `BackdropCover`.
- Migrated durable audit event log stream path from `$XDG_DATA_HOME` to `$XDG_STATE_HOME`.

## [0.0.54] - 2026-09-05

### Changed
- Renamed the bundled cursor theme from `Aegis` to `Tessera` (`assets/cursors/Tessera/`, `scripts/prepare-tessera-cursors.py`).
- Updated `tessera-lock` PAM configuration (`contrib/pam/tessera-lock`) and documentation to delegate secret vault auto-unlock to `pam_sigil.so` (sigil ADR-0001 / portal ADR-0020).

## [0.0.53] - 2026-09-05

### Changed
- Upgraded Optics dependencies to `v0.0.34`.

## [0.0.52] - 2026-09-04

### Added
- Embedded unknown.svg as default fallback icon for apps without desktop icons.
- Modal focus trapping, transient subtree positioning, and attention pulses.
- Dynamic proportional re-anchoring on tear-off drag from maximized/fullscreen state.

### Changed
- Completed project rename from Aegis to Tessera across crates, IPC socket (`tessera-ipc.sock`), systemd services, PAM module, environment variables (`TESSERA_*`), and documentation.
- Corrected backdrop frost and liquid glass separation across shell components.


## [0.0.51] - 2026-08-30

### Changed

- Removed Super+T keybinding and tiling layout engine in favor of floating window management.
- Upgraded Optics dependencies to `v0.0.32`.

## [0.0.50] - 2026-08-29

### Changed

- The screenshot region selector and portal window/output pickers no
  longer render as liquid-glass bodies. A selection is a capture marker,
  not a surface: the framed content stays pixel-exact — no backdrop blur,
  no refraction — inside a square-cornered border, and the dimmed scrim
  hole now matches the captured rect exactly instead of previewing
  rounded corners that the PNG keeps. Dragging no longer submits backdrop
  capture or analytic-glass work; only the pixel-picking loupe keeps its
  glass lens, and the status pills keep their floating-chrome glass.
- The HUD's status chip now names what it shows instead of glyph-only
  hints: the network cell carries the associated Wi-Fi network's SSID
  (ellipsized at a fixed budget, so long names cannot push the chip),
  Bluetooth carries its localized on/off word beside the glyph, and a new
  speaker cell carries the default sink's level — or the localized
  "Muted" word — with tiered volume icons matching the command panel. The
  audio cell appears only when an audio service answered; it is absent
  rather than a fabricated `0%`.
- The Wi-Fi SSID probe is now daemon-neutral: `iwgetid -r` remains the
  first choice, with `iw dev <if> link` as a fallback where
  wireless-tools is absent, so iwd, wpa_supplicant, and NetworkManager
  stations all resolve the same answer without caring which service owns
  the radio.
- The command panel now paints an opaque, scheme-adaptive canvas and solid
  elevated surfaces instead of stacking liquid glass over a full-screen
  blurred backdrop. Its layout and controls are unchanged, while opening the
  panel no longer submits backdrop capture, blur, or analytic-glass work. The
  new semantic palette follows the desktop appearance with Apple-style
  grouped grays, white or elevated-gray surfaces, quiet separators, and
  system-blue interaction states.
- Removed the retired inspiration-specific command-panel palette from
  `aegis-design`, including its token type, theme builders, painted material,
  and tests. The design API now exposes only semantic product roles used by
  current components ([ADR-0144](docs/adr/0144-product-semantic-design-vocabulary.md)).
- Offscreen backdrops now use an explicit Optics composition DAG instead of
  one hard-coded global frost/glass stack. Chrome may declare a layer that
  samples the scene or another stable layer id, enabling cover blur → glass
  → glass and branched cumulative effects. The planner validates cycles,
  accumulates sampling ROI through every edge, keeps disconnected regions
  separate, and allocates resolved intermediates only for layers with
  downstream consumers. Existing flat backdrop declarations remain fused
  into a compatibility root layer ([ADR-0143](docs/adr/0143-explicit-offscreen-composition-dag.md)).
- Promoted every Optics dependency to `v0.0.29` and aligned with its Rust
  binding surface: `flux::Format` variants renamed from C-style
  constants to idiomatic Rust (`Bgra8Unorm`, `Rgba8Unorm`, `Rgb10a2Unorm`,
  `D32Sfloat`, …), the canvas pass bracket unified into
  `begin_frame(Some(&frame), clear)` / `end_frame_checked()` (the frame-less
  CPU form is `begin_cpu`), and dma-buf imports now take `OwnedFd`s by value
  so ownership is enforced by the type system — the renderer and capture
  stream no longer hand-orchestrate `dup`/`close`/`mem::forget` on import
  error paths.

## [0.0.49] - 2026-08-25

### Changed

- Promoted Optics dependencies from `v0.0.27` to `v0.0.28` across all
  workspace crates: the layered backdrop material compositor (`prism_backdrop_layer`,
  ADR-0079) and the table scroll row hit-test repair in lens.
- Liquid glass now composes **inside** the frosted backdrop instead of
  over it: the compositor's backdrop pass issues one layered material
  dispatch (new Optics `prism` backdrop-layer material) that writes the
  frost sheet first and then evaluates every glass body against the
  frosted image, so a glass body refracts and frosts the frost beneath it
  rather than bypassing it into the sharp desktop. The command panel's
  island bodies no longer punch through the fullscreen veil; bodies that
  declare their own frost rect (dock, HUD chips, prism pane, modal panels)
  now sit visibly on that frost, and the layer image is a complete opaque
  background so a lens never samples a transparent hole or a premultiplied
  edge fragment
  ([ADR-0142](docs/adr/0142-layered-glass-backdrop-compositor.md)).
- Scheme-adaptive veils moved **into** the frosted backdrop as declared
  washes (`BackdropRegion::wash`, blended by the layered material beneath
  every glass body): the command panel's ink/pearl scrim, the launcher's
  dim, the prism spotlight's veil, and every modal prompt's full-display
  dim. Their chrome-painted scrims are deleted — a painted veil sat between
  the frost and the analytic glass, hiding the glass's refraction and
  splitting the layer stack into "effects below, paint above"
  ([ADR-0142](docs/adr/0142-layered-glass-backdrop-compositor.md)).
## [0.0.48] - 2026-08-24

### Changed

- Promoted Optics dependencies from `v0.0.26` to `v0.0.27` across all
  workspace crates: the glyph-atlas page-0 image leak fix on
  `atlas_clear` (a 16 MiB dedicated `VkDeviceMemory` per clear on long
  sessions with glyph churn), and two ghost-snapshot repairs in lens —
  a ghost-only fade no longer stalls once the base tree is clean, and
  snapshot command counts no longer corrupt the heap under OOM
  truncation or free the static empty-string payload.

- The lock stack now broadcasts the desktop's lock state over the
  freedesktop-standard logind channel
  ([ADR-0141](docs/adr/0141-locker-broadcasts-the-logind-session-lock-boundary.md)):
  when the compositor confirms the secure lock frame, `aegis-idle` calls
  `LockSession()` on its own logind session (so `LockedHint` is truthful
  and subscribers of the `Session.Lock` signal — secret vaults, keyrings,
  agents — see the same authoritative event), and on an authenticated
  unlock it calls `UnlockSession()`. Best-effort and skipped entirely
  under `--no-logind` or without a logind session; the lock UI never
  waits on the system bus.
- `aegis-lock` commits credentials after a successful authentication
  (`pam_setcred(PAM_ESTABLISH_CRED)`, plus an optional `session` line in
  the packaged `/etc/pam.d/aegis-lock`). Besides running the stack's
  other committing hooks like any credential-proving locker, this is the
  firing point at which `pam_aegis` plants the portal vault's unlock
  token, letting a password-mode vault re-unlock silently after a screen
  unlock instead of prompting.

- Redesigned the application launcher's open/close animation (the Dock's
  "Applications" tile) into the Dock's motion family. The reveal is now one
  spring with the Dock's own stiffness/damping pair (ω₀² = 900, ζ = 0.85 —
  the same constants as the Dock's magnification wave and tile-birth
  springs) shaped through two smoothstep windows, mirroring the Dock's
  autohide morph read in reverse: the scrim and backdrop blur travel the
  whole reveal, while the search field, cells, and pagination stay absent
  for the opening stretch and then grow in — and drain out ahead of the
  veil on close. Content lifts off the Dock's reserved edge toward the
  output centre (a side dock pushes it in from that side instead of the
  old hard-coded downward slide), icons grow from a seed area rather than
  cross-fading, and hit targets only exist once the content window opens.
  This replaces the previous stack of three unrelated curves (raw spring
  opacity, `ease_out_cubic` slide, `sqrt` icon scale) with one spring, one
  curve, two windows. `smoothstep` moved from `aegis-dock` into the shared
  `aegis-ui::motion` vocabulary (ADR-0139) and the Dock now uses it from
  there.

### Added

- The command panel's right column grows two quick-control surfaces
  beneath the network monitor: a **Work Mode** switcher (one-click
  segmented toggle over the session power modes — Balanced, Stay Awake,
  Dashboard Lock — with the live behavioral hint under the active pill)
  and a **Power & Session** panel (Lock Now, Suspend, Restart, Power
  Off). The panel column scales the four stacked surfaces
  proportionally when the display is too short for the ideal heights,
  the same discipline the cluster already applied to width. Suspend /
  Reboot / Power Off ride the existing `SystemAction` IPC
  (`aegis system suspend|reboot|poweroff` from `aegis-commands`), so the
  prompter never grows a privileged path to the host lifecycle.
- Pointer motion over modal chrome (an open command panel) now moves the
  hardware cursor at input cadence through an out-of-band cursor-plane
  commit instead of inheriting the composite frame's pacing. The panel
  still forces the composite frame — hover state must repaint — but the
  KMS cursor plane is independent of the primary flip, and tying the
  sprite to the repaint rate was visible stutter exactly where the
  pointer is watched most closely.

### Fixed

- `wl_surface.damage_buffer` is now mappable through `wp_viewport`: the
  8-way transform remap runs first, then the viewport's src-crop +
  dst-stretch (or the plain buffer-scale division) lands the rect in
  surface-local logical coordinates with outward rounding. Historically
  any viewport meant "unmappable" ⇒ full damage, so every
  fractional-scale client (Chrome, GTK4, Electron on HiDPI) paid a
  whole-buffer CPU copy plus a whole-texture GPU upload per commit —
  the dominant memmove storm on the compositor main loop.
- An unlocalizable commit no longer poisons the rest of its render
  interval: `unknown_full` stays absorbing within the frame, but
  precise rects from later commits in the same interval accumulate
  alongside it, so the acknowledging present clears both states together
  and the next frame resumes incremental updates instead of inheriting a
  stale full-damage latch (one damage-less commit used to force
  whole-buffer copies for every commit after it until present).

## [0.0.47] - 2026-08-23

### Changed

- Promoted Optics dependencies from `v0.0.25` to `v0.0.26` across all
  workspace crates: the canvas hot-path lock elision (per-submit pipeline
  memo, lock-free default-sampler handle) and the continuous Wayland
  scroll channel reaching `scroll_pixels_*`.

### Fixed

- Cursor motion no longer queues behind composite frames. A cursor-only
  atomic commit previously restated the primary-plane FB/CRTC and requested
  a page-flip event, which made it participate in primary-plane
  bookkeeping: while any composite flip was in flight the commit returned
  `EBUSY` and pointer motion was deferred to the next render transaction —
  serializing the hardware cursor to the composite frame rate exactly when
  the compositor was busiest (dock animations, live backdrop effects,
  streams, continuously updating clients) and making the pointer visibly
  step at 60–95 fps on a 120 Hz panel. The cursor plane is now committed
  independently: the request touches no primary-plane property, requests no
  flip event (KMS executes commits from one file description in submission
  order and the request restates complete cursor state, so consecutive
  commits supersede rather than race), and plain pointer motion is landed
  out-of-band from the render schedule instead of waiting for the next
  render transaction to open. Software-cursor fallback, client cursor
  surfaces, chrome pointer ownership, drags, and the session lock keep the
  ordinary composited path.

### Added

- Session power modes (ADR-0140) replace the single Always On toggle's
  blanket idle inhibition with policy over the staged idle pipeline.
  `balanced` (the default) arms dim, lock, display-off, and suspend;
  `secure` arms dim and lock but never blanks; `awake` arms dim only. The
  command panel's Quick Controls compose the mode from two switches —
  Keep Screen Awake and Automatic Lock — `aegis system power-mode <mode>`
  selects it from the CLI, and `Command::System { action: SetPowerMode }`
  carries it over IPC. Mode changes re-arm the coordinator's idle
  notifications live, without a process restart. The mode is session-scoped
  and not persisted; manual locking and lock-before-sleep apply in every
  mode. `SystemStatus.power_mode` is additive (no protocol bump), and
  `idle_inhibited` remains as a derived mirror for older readers.

### Changed

- Motion mechanism is now shared instead of duplicated: the dock's tile
  magnification wave and the launcher's reveal spring use the analytic
  spring from `aegis-ui::motion` instead of per-component integrators
  (ADR-0139). Motion feel is unchanged — the same stiffness, damping, and
  settle thresholds are preserved.
- Renamed the System Settings **Touchpad** page into **Input**. The single
  `input` module now owns keyboard, mouse, and touchpad policy; the
  placeholder `mouse` and `keyboard` routes are gone. The settings IPC
  snapshot's `touchpad` field became `input` (`InputStatus`) and the
  `SetTouchpad` action became `SetInput` carrying the complete
  `InputConfig` (protocol version 31).

### Added

- Floating windows can now cast a **soft blurred shadow** through the new
  Optics `flux_shadow_filter` operator (ADR-0139 / optics ADR-0074):
  `[ui] window_shadow = "soft"` renders a rounded-rect mask per floating
  window, blurs it on the GPU at the frame's pass boundary, and composites
  the premultiplied shadow beneath each window tree. Focus modulates the
  shadow's opacity. `"resize"` (default) keeps the historic 4-px stroke
  shadow; `"none"` disables shadows entirely. Tiled, maximized, fullscreen,
  and minimized windows never cast one. Live reload applies immediately.
- Keyboard repeat speed and repeat delay are now configurable
  (`[input.keyboard]`, `repeat_rate` / `repeat_delay_ms`). The compositor
  advertises the values as `wl_keyboard.repeat_info` so clients repeat
  locally; already-bound keyboards receive the new rate immediately. The
  input-method keyboard grab now advertises the same policy instead of a
  divergent hardcoded 25 cps / 600 ms pair.
- Mouse pointer speed and scrolling are now configurable
  (`[input.mouse]`): natural scrolling, libinput acceleration
  (`pointer_speed`), and a wheel motion multiplier (`scroll_speed`). Plain
  mice are retained and configured by the direct DRM backend instead of
  being dropped at hotplug.
- Touchpad scroll speed is now configurable
  (`[input.touchpad] scroll_speed`), applied by the compositor to both
  two-finger/edge sequences and high-resolution wheel motion.

## [0.0.46] - 2026-08-22

### Changed

- Promoted Optics dependencies from `v0.0.23` to `v0.0.25` across all workspace
  crates. Adopts Optics v0.0.25 C ABI size guards (`lens_desc.size`), updated
  SONAME definitions (`libflux.so.0.0` / `liblens.so.0.0`), and resolves runtime
  compatibility issues when running against system-installed Optics 0.0.25
  libraries.

## [0.0.45] - 2026-08-22

### Fixed

- Routine capability polling no longer floods the durable audit store. The
  AT-SPI adapter long-polls `NextAccessibilityAction` every 100 ms and
  re-queries `GetAccessibilityWindows` every 750 ms, and every timed-out
  poll and successful scan query was appended to
  `events-v2.jsonl` — about 5.4 KiB/s (460 MiB/day) of fsynced hash-chained
  records that each recorded "nothing happened". Long-lived sessions wrote
  2.64 million such records (99.5% of a 1.22 GiB file), filled the root
  filesystem, and the resulting `ENOSPC` on the next audit append
  fail-stopped the compositor (abort by design, ADR-0104). Per ADR-0135 a
  timed-out poll and a successful scan query decide nothing and journal
  nothing; action delivery, handler errors, and authorization refusals remain
  durable, so the store now grows only with real authority decisions.

- Opening a large durable audit history no longer keeps the compositor's
  first frame behind a complete JSON/hash-chain scan or retains every decoded
  record in memory. An owner-only, HMAC-authenticated checkpoint restores the
  bounded live projection and small uncheckpointed tail on the startup path;
  the older prefix is still completely verified in the background, and no
  new authority record may extend it until that verification succeeds. A
  first open without a checkpoint performs one complete streaming scan to
  establish the anchor. The store now refuses writes before crossing its
  configured hard size ceiling or filesystem reserve, without deleting or
  rotating history (ADR-0136).

### Added

- The new startup-only `[audit]` configuration table sets
  `max_store_mib` (default 2048), `min_free_mib` (default 512),
  `checkpoint_interval_mib` (default 8), `segment_max_mib` (default 64),
  and `retain_segments` (default 0, keep everything) for the durable audit
  store.

- Sealed audit segments and explicit retention (ADR-0137). When the active
  stream reaches `segment_max_mib` it is sealed into a compressed immutable
  segment under `audit/segments/` — the chain is verified end to end while
  compressing, and the fresh active stream continues it without resetting
  sequence numbers. An HMAC-authenticated manifest records every segment's
  chain identity, compressed digest, and export acknowledgements; startup
  verifies each segment against it and fails closed on mismatch. The new
  `aegis audit status|verify|export|prune` commands manage the lifecycle:
  pruning requires an export acknowledgement recorded by
  `aegis audit export` (or `--force`), and every removal is preserved in the
  manifest's pruned history. With `retain_segments` configured the store
  reaches a bounded steady state instead of marching toward the
  `max_store_mib` fail-stop.

- `Super+F11` toggles the focused window between fullscreen and its prior
  state. This is the compositor-side counterpart of the client's
  `xdg_toplevel.set_fullscreen` request: a window that never asks for
  fullscreen itself — a game that only ships a windowed mode, for example —
  can be put into the same output-covering, chrome-suppressing state, with
  the pre-fullscreen floating geometry restored on exit. The dock, HUD, and
  wallpaper already stand down under `SpaceUse::Fullscreen`, so no new
  chrome-suppression path was needed. The action is rebindable as
  `fullscreen` in `[[keybind]]`; bare `F11` stays unbound so an
  application's in-app fullscreen shortcut keeps working. The new IPC
  command `SetFullscreen { id, fullscreen }` (protocol 30) and its
  `TransactOp` mirror expose the same operation to clients and
  `aegis window fullscreen <id> <on|off>`.

## [0.0.44] - 2026-08-21

### Fixed

- Close-transition dma-buf ghost frames handed Flux the closing frame's own
  file descriptor. Flux closes the plane fd on a successful import (see
  `flux/dmabuf.h`), and the ghost's `DmabufBuffer` closes the same fd again
  when the transition settles — a double close that could take down an
  unrelated descriptor (socket, shm, or another client's buffer) after the
  number got recycled. The ghost import now duplicates the fd first and
  closes the duplicate on error, mirroring the live surface path.

- Two compositor tests read or wrote the developer's real session state:
  `initial_size_restores_main_windows_but_not_same_app_transients` depended
  on the contents of `~/.local/state/aegis/window_state.json` (a pre-existing
  entry or the store's 500-entry prune made the assertion machine-dependent),
  and the new geometry-bound test wrote churned entries to it. Both now run
  against a scratch store and path.

### Changed

- Compositor frame-path cost on busy desktops. The damage assessment, the
  direct-scanout planner, and the render pass each recomputed the
  presentation-visible set plus the opaque-occlusion walk (an O(windows ×
  surfaces) pass with per-window allocations) — eight identical computations
  per presented frame. They now share one snapshot per iteration
  (`Server::desktop_frame_sets`), and the scanout planner reads counts from
  it instead of collecting full per-surface damage/opaque clones before the
  cheap SHM rejection.
- Animated wallpaper memory. Animated GIF/WebP wallpapers retained every
  composited frame at full canvas size for the source's lifetime — a
  1920×1080 animation of a few hundred frames pinned gigabytes of RSS. The
  retained set is now budgeted (256 MiB / 512 frames); past the budget,
  further frames composite into the accumulator but fold their durations
  into the final retained frame, preserving the loop's wall-clock span.
- Animated wallpapers under a fullscreen window or the session lock: the
  animation kept scheduling full-output composites (plus backdrop
  recapture where glass chrome exists) for pixels that cannot reach the
  display. The damage terms are now gated on the wallpaper being visible.
- Per-frame allocation churn: the incremental SHM damage upload allocates
  its staging buffer per frame (up to several MiB for a large damage box at
  commit rate); it now reuses a high-water scratch buffer like the GC path.
  `Server::set_minimize_targets` rebuilt its HashMap every frame in the
  steady state; it now no-ops when the report is unchanged. The switcher's
  window snapshot is only cloned when the switcher can present (open or
  closing) instead of every rendered frame.
- Background application rescans ran every 5 s despite the documented 30 s
  cadence (a second, shadowing constant kept the old interval). The
  constants are unified at 30 s. Resource-stat samples no longer repaint
  the whole shell every 2 s when the command panel (their only consumer)
  is closed, and the touchpad-status probe (several libinput queries plus
  a device-name allocation) moved off the per-frame path to a 3 s cadence.
- Shell (chrome) rendering now opens an upload batch around the Lens
  replay pass. Glyph-atlas flushes during chrome text draws previously
  each performed their own queue submit and transient command-pool
  allocation; the batch joins them into one submission per frame (nested
  scopes compose safely with the aegis-render batches on Optics v0.0.23).

### Security

- The parsed-ICC-profile cache grew without bound: profiles are
  client-supplied blobs (up to 16 MiB each through `wp_color_management_v1`),
  so a same-uid client could grow compositor RSS for the session by
  streaming distinct blobs. The cache is now LRU-bounded (32 profiles) and
  the parse-failure set is capped.
- Remaining unbounded client-controlled collections: committed
  xdg-activation-v1 tokens (a client that commits and never activates, then
  disconnects, pinned them forever) now carry a 30 s TTL and a count
  ceiling; `wl_surface.damage` / `damage_buffer` accumulation between
  commits and `wl_region` rectangle lists now collapse to a conservative
  bounding box past a rectangle budget (they previously grew until the
  client chose to commit or destroy the region); the in-memory
  per-`app_id` geometry map mirrors the persisted store's 500-entry ceiling;
  and the SNI tray's theme-icon memo is count-bounded.

## [0.0.43] - 2026-08-20

### Fixed

- Window-drag jank and input lag on multi-client desktops: the renderer's
  per-frame texture GC compared live surfaces by their `SurfaceRec` heap
  address while the texture caches key the very same surfaces by their
  `wl_resource` pointer. The two never coincide, so every cached texture
  was dropped every frame and the next composite rebuilt each one through
  `flux_image_create` — a full CPU→GPU copy per surface per frame. This
  also disabled the in-place `update_region` fast path introduced in
  0.0.42 (its cache-hit gate was always false by composite time); both
  the incremental damage upload and the batched single-submit upload now
  engage as designed. Live profiling during window drags showed 1042 of
  1044 upload samples going through texture re-creation and libinput
  reporting 21–26ms event-processing lag; after the fix, cached textures
  survive across frames and only the committed damage is uploaded.

## [0.0.42] - 2026-08-20

### Added

- HDR and color pipeline: Optics upgraded to v0.0.22, whose Rust bindings
  expose batched texture uploads (`Device::uploads_begin`).

### Changed

- Compositor performance on HiDPI high-refresh outputs. Profiling a live
  session on 3072x1920@120Hz showed the main thread spending 78% of its CPU
  in memory copies — 63% under per-frame whole-texture recreation for
  continuously-updating SHM clients (terminals, browsers) and 15% inside the
  Wayland SHM commit copy — plus 41% of a second profile in command-pool
  resets from per-upload queue submits. Two conservative damage policies
  (any input event and any pending chrome animation forced a full-output
  composite) amplified every client frame and dock/agent-feedback animation
  into full-screen work. Cursor lag (libinput reporting 23–33ms event
  processing lag) and animation jank were the visible symptoms.
- Texture uploads: a same-size refresh of an existing texture now updates it
  in place (`Image::update_region`) instead of destroy/recreate, and every
  composite submits all of its texture uploads as one batched queue submit.
- Damage localization: chrome components can declare their animation
  footprint (`Chrome::damage_region`) — implemented for the dock (capture
  envelope, live-preview panel, tooltip band), agent feedback (window mask,
  pointer/label footprint, background pills), toasts, and the HUD — so a
  ticking dock spring or a fading agent-operation overlay repaints only its
  band instead of the whole output. Pointer-only input repaints the swept
  cursor footprint unioned with the animated-chrome region; keys, buttons,
  and unlocalizable animation states keep the conservative full repaint.

## [0.0.41] - 2026-08-20

### Added

- HDR and color pipeline: `[[output]]` config entries now support
  `sdr_white_nits` (80.0–500.0 nits, ITU-R BT.2408 default 203.0) and pass it
  to the Flux HDR surface. Optics upgraded to v0.0.21 featuring BT.2390 EDR
  highlight rolloff for HDR destinations.

### Changed

- Application icon scanner: rescanning interval increased from 5s to 30s with
  catalog/snapshot change debouncing to skip redundant icon decoding on the
  worker thread when the installed desktop applications are unchanged.
- Compositor presentation and lifecycle: renderer garbage collection and frame
  start are triggered across direct-scanout and no-damage presentation paths.

### Fixed

- Launcher close flash (whole-screen blink at the moment of dismissal): the
  reveal spring is underdamped and crosses zero while settling, and the
  backdrop-blur gate keyed on the raw spring value toggled the full-screen
  blur off/on at each overshoot crossing — a capture teardown and rebuild
  mid-fade. The gate now holds through the whole settle (`anim_active`),
  and the blur radius stays constant for the session instead of easing per
  frame (the radius is part of the compositor's capture key, so easing it
  forced a full-screen re-capture on every exit frame; any frame whose
  rebuild did not deliver fell through to the sharp desktop under the
  thinning veil).
- Launcher search field and grid selection are scheme-following surfaces
  instead of the popover/menu glass, which is translucent white in both
  appearances: new `launcher_field_surface` (dark translucent glass in the
  dark appearance, white in the light one) and `launcher_selection` wash
  follow the desktop color scheme, so the dark theme reads 透黑 rather than
  a translucent-white bar over the blurred veil.

## [0.0.39] - 2026-08-20

### Fixed

- Application launcher (`Applications` dock tile) reveal and dismissal:
  - The HUD status chips now fade out while the launcher owns the output
    instead of floating a second frost inside its full-screen backdrop
    blur; the dock below the launcher's work area stays visible.
  - Two-finger touchpad swipes page the launcher grid only after a
    deliberate 48 px of travel (and 160 px per additional page in the same
    gesture), replacing the ±0.05 px hair trigger that made an accidental
    graze flip pages. Mouse-wheel detents still page exactly once each.
  - Closing the launcher no longer flashes: the backdrop blur radius now
    eases down with the exit fade instead of switching off at a 1% alpha
    threshold, and the modal (pointer capture, backdrop regions) is held
    until the fade fully settles rather than released at 1%.
  - Opening Prism over the launcher fades the launcher out through the
    same exit animation instead of dropping the scrim and blur in one
    frame.
- Launcher light-appearance legibility: the shell now re-tones the lens
  context theme when the desktop color scheme changes (bare lens glyphs
  such as the search icon and pagination chevrons previously kept the
  creation-time dark foreground, rendering near-white on white glass), the
  grid labels/caret/pagination anchor to a new scrim-appropriate text tone
  that stays light in both appearances (the veil stays a dark wash), and
  the generic no-icon app chip became a documented scheme-invariant
  design token.

## [0.0.38] - 2026-08-20

### Fixed

- Unified renderer surface GC lifecycle: garbage collection across the desktop, lock screen, window switchers, and preview scenes now sweeps only surface IDs dead across the entire compositor, eliminating spurious resource recycling churn.
- Removed redundant `renderer.begin_frame()` calls ahead of `begin_opaque_frame` in offscreen interaction domain capture and stream rendering passes.

### Documentation

- Added triage guide for popup, card, and transient window positioning issues (`docs/dev/internals/investigations/popup-positioning.md`).

## [0.0.37] - 2026-08-19

### Added

- `ext_data_control_manager_v1`: clipboard managers such as `wl-clipboard`
  can set and read the selection without a focused surface. Both clipboard
  protocol families (`wl_data_device` and ext-data-control) now view and
  mutate the same per-seat selection, and selection changes notify both
  symmetrically (ADR-0133).

### Fixed

- Clipboard transfers between the two protocol families no longer corrupt
  the source client's protocol stream. `wl_data_source` and
  `ext_data_control_source_v1` use *different* event opcodes for the same
  logical `send`/`cancelled` events; when a clipboard manager
  (`wl-paste`) read a selection a GUI application had set through
  `wl_data_device` (every Ctrl+C), the data-control offer posted a
  data-control opcode to the app's `wl_data_source`, desynchronising its
  stream instead of transferring the payload. Every selection and every
  offer now carries the interface family of its source and marshals
  events accordingly; the reverse direction (a focused app pasting a
  `wl-copy` selection) is fixed symmetrically. Both directions are verified
  end-to-end against real binaries: a `wl_data_device` GUI client against
  `wl-paste`, and a focused GUI client against `wl-copy`
  (`tests/clipboard_probe.c`).
- Destroying a clipboard source no longer leaves dangling back-pointers in
  offers built by the other protocol family: a `wl_data_source` teardown
  now also nulls matching `ext_data_control_offer_v1` records (and vice
  versa), so a late `receive` fails closed instead of addressing freed
  memory. An Interaction Domain migration additionally revokes the
  migrated client's data-control devices and offers, matching the
  existing wl_data_device revocation. A data-control device destroyed
  after its seat was quiesced is likewise scrubbed from every runtime
  list, so a later selection change cannot post to a freed resource.
- Clearing the primary selection (`wl-copy -p --clear`) no longer clears
  the regular clipboard. aegis models one selection per seat and does not
  send `primary_selection`; the `set_primary_selection` request was
  incorrectly aliased onto the regular selection, so a manager's
  primary-clear also wiped the user's Ctrl+C clipboard. The request is now
  ignored, which is the protocol-conformant "primary unsupported"
  behaviour.
- Popups no longer detach from their parent window. Moving, tiling,
  maximizing, fullscreening, minimizing, or restoring a toplevel now carries
  its whole popup subtree (menus, tooltips, combo boxes, nested submenus)
  by the same delta, so an open menu stays anchored to the window it
  belongs to instead of floating at a stale absolute position over other
  windows.
- Newly launched applications no longer open behind every existing window
  without focus. The focus-stealing-prevention change in 0.0.36 only
  recognized launch placements, the focused client's own windows, empty
  workspaces, and activation tokens — so a first launch from the app grid
  or dock (which registers no launch placement) was demoted to the bottom
  of the stack. A first map of an app that was not running, and any dialog
  with a live parent (including cross-client portal permission prompts
  wired through `zxdg_importer_v2`), now takes initial focus as the user
  expects. Background second windows of an already-running app still do
  not steal focus, and FSP rejection no longer reorders the stacking at
  all (ADR-0133).
- `wl-copy` no longer hangs and `wl-clipboard` windows no longer appear in
  the window switcher. wl-clipboard needs keyboard focus to set the
  clipboard through `wl_data_device` and creates an invisible 1x1 toplevel
  to get it; under the 0.0.36 focus policy that toplevel was demoted
  instead of focused, so the selection was never accepted. With
  ext-data-control-v1 advertised, wl-clipboard uses it and never creates
  the helper window (ADR-0133).

## [0.0.36] - 2026-08-19

### Added

- `aegis-ui` composite component library and chrome scaffolding for modal security prompts, settings rows, HUD chips, popup menus, and candidate pickers (ADR-0132).

### Fixed

- Duplicate windows no longer open exactly on top of each other. A newly
  mapped root toplevel whose resolved origin (window rule, remembered
  position, or session geometry) exactly collides with a live window's
  origin is shifted diagonally to the first free origin on the fallback
  cascade's diagonal (+32/+32 logical pixels per step, at most 8 steps,
  clamped into the output). The stagger is session-scoped: it is folded back
  before remembered geometry is persisted, so it never reaches
  `window_state.json` and placement does not drift across sessions. Moving
  or resizing the window adopts the chosen position as the remembered one (ADR-0131).
- Command Panel liquid-glass shadow flicker: the backdrop effect-composite
  fingerprint is now tracked per swapchain frame slot, matching the
  per-slot composite image it describes. A material-only change (tab
  switch, appearance change, adaptation step) previously marked itself
  consumed after rebuilding only one slot, so the remaining in-flight slots
  kept presenting the previous shadow/glass composite and the visible
  shadow alternated between two versions while the ring rotated. A material
  change during a partial capture refresh now also widens the refresh to
  every capture region so no composite area retains the old material.

## [0.0.35] - 2026-08-18

### Added

- Development environment variable reference and nested backend debugging documentation.

### Changed

- Modernized Command Panel with a floating HUD layout: top-left profile chip, top-right notifications stream, centered glass page view, navigation pills with spotlight beam projection, and right telemetry monitor column.
- Streamlined liquid glass rendering by removing the background scrim quad and painted borders to emphasize physical optical refraction and eliminate stencil invalidation flash.
- Cleaned up `aegis-lock` BSOD style rendering.

## [0.0.34] - 2026-08-18

### Changed

- Promoted Optics dependency to `v0.0.17`, incorporating target attachment pooling per slot by dimension to eliminate framebuffer recreation thrashing across multi-target composition passes (HUD, panels, backdrop blur).
- Modularized `aegis-lock` visual styles across discrete style backends (`bsod`, `centered`, `cinematic`, `qr`).
- Decoupled per-output presentation pacing and added immediate surface texture cache eviction upon `wl_surface.destroy` in `aegis-render`.

## [0.0.33] - 2026-08-17

### Added

- SHM stream presentation pacing regression test (`forcing_due_shm_paces_and_drives_presentation_without_client_damage`)
  covering first-frame forcing, mid-interval backoff, interval expiry re-forcing, and pacing
  reset on frame record across a 60 FPS shared-memory fallback stream.

## [0.0.32] - 2026-08-17

### Fixed

- Shared-memory stream presentation pacing:
  - Account for SHM stream forcing in presentation skip decisions (`cursor_only_eligible`
    and `NoDamage` checks), ensuring shared-memory fallback streams consistently pace
    at the full 60 FPS target rate on quiet desktops.
  - Automatically queue compositor redraws upon completing stream frame delivery
    when output streams are live to eliminate frame latency gaps.
  - Fold recording indicator chip into HUD left status chip group.

### Fixed

- Screen capture and portal recording flow reliability:
  - Discard penalty delays on transient slot ring busy drops in the compositor,
    allowing immediate frame capture as soon as consumer buffers are returned.
  - Cancel and disarm active interactive pickers, confirmation prompts, and
    screenshot freeze states when IPC clients disconnect abruptly, preventing
    deadlocks and stale state on rapid client restarts.
  - Isolate non-fatal client errors in the compositor main event loop so transient
    presentation / input anomalies do not terminate the display server.

### Fixed

- Screen recordings and casts through the portal no longer starve at
  ~1–3 fps. Output streams pace presentation at their negotiated
  `max_fps` again (ADR-0130): a due stream forces a frame even on a
  static desktop, cursor motion on the hardware cursor plane reaches the
  stream, and direct scanout is disqualified while an output stream
  lives so fullscreen video and games are captured instead of
  page-flipping past the compositor.
- `wp_color_management_v1` no longer kills clients over optional HDR
  metadata. `set_max_cll`/`set_max_fall` are ungated by the protocol but
  were answered with a fatal `unsupported_feature` error, which
  disconnected mpv the moment its colorspace hint engaged. They are now
  accepted and remembered, and `set_luminances` is implemented and
  advertised.
- mpv misdetecting an SDR desktop as HDR (forcing PQ and engaging the
  colorspace hint on its own). Output image descriptions never sent the
  `luminances` event, leaving clients a zero reference white; SDR
  outputs now report sRGB anchored at the BT.2408 reference white and
  HDR outputs report the backend's HDR10 peak.
- `wp_image_description_v1.ready`/`failed` events were posted without
  their mandatory arguments — a garbage `identity` vararg for `ready`
  and a missing message string for `failed`, the latter a compositor
  crash risk on the ICC validation path. `ready` now carries a real
  record identity, which also lets clients de-duplicate the pipeline
  description across `get_preferred` calls.
- The sRGB transfer function is now spelled per the bound interface
  version (`srgb` for v1 peers, `compound_power_2_4` from v2) in both
  the advertised set and the info events, and both spellings are
  accepted from clients; previously a v1 client sending `srgb` (9)
  received a fatal `invalid_tf` error.

## [0.0.29] - 2026-08-16

### Added

- Built-in scope claim refusals now log why a claimant's executable
  could not be resolved — for example EACCES from a non-dumpable peer,
  whose `/proc/<pid>/exe` is unreadable — instead of a bare
  `peer executable None`. The `peer_executable` handler contract now
  documents that built-in scope claimants are platform components and
  must stay dumpable.

## [0.0.28] - 2026-08-16

### Fixed

- Full-screen blur covering every window. The shell's backdrop-region
  aggregation treated an empty region list from a blur-requesting
  component as an implicit full-screen region. Since the dock requests
  blur (sigma 12) while declaring no rectangular regions at rest — its
  glass body carries a `capture_bounds` footprint instead — the
  synthesized full-screen region survived the frost filter and the
  blurred composite was drawn over the whole output, also forcing a
  full-screen capture that blocked direct scanout. Empty region lists
  now contribute no rectangular frost; components that want a
  full-screen backdrop declare it explicitly.

## [0.0.27] - 2026-08-16

### Added

- Color management (ADR-0129). The compositor now implements
  `wp_color_management_v1` (v1): clients tag buffers with parametric
  (primaries + transfer) or ICC image descriptions, applied at commit and
  honored by the renderer through flux image color tags on both the shm
  and zero-copy dma-buf paths. Ten-bit client formats
  (XBGR/ABGR2101010) are advertised and imported. On the output side, the
  DRM backend negotiates the framebuffer encoding per session: 8-bit sRGB
  by default, 10-bit deep color when every output opts in
  (`[[output]] deep_color`), and BT.2020 PQ HDR when every output opts in
  (`hdr`) and proves ST 2084 through EDID — with the connector
  `Colorspace`/`HDR_OUTPUT_METADATA`/`max bpc` properties programmed (and
  reset on SDR transitions). A per-output `icc_profile` entry renders the
  framebuffer in that display's actual color space. Per-output EDID color
  capabilities surface through `OutputInfo`/IPC. `[night_light]` schedules
  a gamma-table color-temperature fade (enable/temperature/start/end/
  fade_seconds).
- Occlusion-safe window streams (ADR-0127, IPC protocol 29). A
  `StreamTarget::Window` stream now renders the window's complete surface
  tree into its own cached offscreen target, independent of presentation,
  instead of cropping the shared desktop frame: an occluded, minimized, or
  foreign-workspace window keeps streaming its real content, and no
  foreign pixels can leak into the capture. The stream renders when the
  window's surface tree committed and its `max_fps` interval elapsed, and
  re-renders the clean tree at the one-second liveness tick; a closed
  window ends the stream, a size change (including a scale change of the
  output under the window) freezes it with `Event::StreamGeometryChanged`,
  and pure position moves are followed silently. Window targets may now
  genuinely opt into the zero-copy dmabuf transport: the same slot ring,
  explicit fences, and consumer-ownership rules as output streams, with
  the SHM fallback (and its warning) where an exportable capture surface
  is unavailable.
- Embedded cursor compositing for streams (ADR-0127, IPC protocol 29). A
  stream started with `cursor: "embedded"` now contains the theme cursor
  wherever its position falls inside the captured region — drawn into the
  capture target on the GPU for dmabuf and window streams, blended into a
  second copy of the frame on the capture worker for SHM output streams
  (per-stream modes make a shared pre-blend incorrect). Only the theme
  cursor is embedded: client-provided cursor surfaces are scene content
  and appear in output streams regardless of mode. On the software-cursor
  fallback (nested or degraded direct display) the presented frame already
  contains the cursor, so `embedded` adds nothing and `hidden` cannot
  subtract it there. `hidden` stays the default and is unchanged.
- Real per-frame damage on stream frames (ADR-0127). Every presented
  frame's damage folds into a per-stream accumulator that is delivered,
  translated into the stream's coordinate space (whole-desktop as
  computed; connector and window targets clipped and shifted), with the
  next frame the consumer receives — including damage from direct-scanout
  frames streams could not capture. Dropped frames fold their regions back
  so nothing is lost to backpressure. The contract stays conservative: a
  forced liveness frame, a moved crop origin, or damage that never
  intersected the target reports one full-frame rectangle, and an empty
  damage list is never sent.
- Output-addressed and renegotiable frame streams (ADR-0126, IPC protocol
  29). `EnumerateOutputs` reports every connector's primary flag and
  physical-pixel rectangle in desktop coordinates, and
  `StreamTarget::Output` accepts an optional connector selector that
  streams just that output's region of the desktop frame — SHM streams
  crop the shared readback, dmabuf streams blit the output's sub-region of
  the presented frame; an unknown connector is refused at start and a
  connector that disappears mid-stream ends the stream. The selector's
  wire shape is backward compatible: `{"type":"Output"}` still means the
  whole desktop. The `max_fps` clamp
  rises from 60 to 240 (default stays 30).
- `Event::StreamGeometryChanged { stream_id, width, height }` (IPC
  protocol 29) freezes a stream whose target geometry changed — a desktop
  resize, a mode change on the streamed connector, or a window resize —
  instead of ending it or silently delivering mismatched frames. A frozen
  stream stays registered but produces no further frames until the client
  restarts it with `StreamOutputStop` plus a fresh `StreamOutputStart`,
  which re-negotiates at the new geometry, dmabuf slot table included.
  The event goes only to connections that negotiated protocol 29; older
  clients simply observe frames stop.
- IPC primitive families and the shared IPC client library (ADR-0125,
  IPC protocol 28). The broker's client-facing protocol now classifies
  into four primitive families. `Observe` reads windows, workspaces,
  outputs, notifications, Interaction Domains, and the journal cursor in
  a single, scope-gated round trip. `Transact` atomically preflights an
  ordered batch of window/workspace/tiling/notification ops with
  optional journal-cursor and Interaction Domain revision preconditions
  and returns the main loop's authoritative per-op receipt — agents no
  longer poll the journal to verify queued commands. Principal-bound
  connections may now `Subscribe` and `SubscribeJournal`; delivery is
  filtered per event by the lane's live scope and fails closed on scope
  narrowing. `GetConnectionState` returns a connection's live grant with
  the scope re-resolved. The new `aegis-ipc-client` crate owns the
  shared client discipline (pairing, credentials, state recovery,
  observation leases) plus a persistent, self-healing connection policy
  with lazy lease renewal and transparent re-pairing; `aegis-mcp` and
  `aegis-atspi` now run on a single persistent connection, and the MCP
  bridge's window, workspace, tiling, and notification tools return
  committed, verified receipts.
- Window open/close transitions (ADR-0124). Windows fade in over 200 ms on
  first map (growing from a one-sixteenth inset rect) and, when closed,
  leave a 180 ms compositor-owned ghost of their last frame that shrinks
  slightly and fades out — for shm and dma-buf clients alike. Ghosts are
  bounded (at most eight; a burst drops the oldest fade early), never
  occlude interactive content, and collapse to one frame under
  `[ui] reduced_motion`, as do opens. The fade rides the existing ADR-0029
  transition channel through a new optional `transition_opacity` the
  renderer applies as a paint alpha on both backing paths.
- The workspace-switch slide is now recorded as shipped: a 220 ms eased
  horizontal strip with per-page clipping and interruptible retargeting had
  landed without a CHANGELOG or roadmap entry; the roadmap and this record
  now match the code.
- dmabuf-transport stream frames (IPC protocol 25) now snapshot the capture
  security generation at blit time and drop any frame whose generation no
  longer matches at delivery, closing the gap with the SHM transport: pixels
  copied before a lock→unlock or VT boundary can no longer reach a consumer
  afterwards.

- A zero-copy output stream whose capture slots are all consumer-owned now
  logs a warning when the stall begins and an info message when frames
  flow again; previously every ring-full drop was silent, and the drop
  counter only reached the consumer attached to a delivered frame, so a
  wedged consumer was invisible in the journal from both sides.
- Built-in IPC scopes now bind to kernel-verified process identity
  (ADR-0128). The IPC server reads `SO_PEERCRED` at accept and refuses any
  peer whose uid differs from the compositor's (defense in depth behind
  the owner-only socket), and a `Hello` naming a built-in scope
  (`aegis-portal`, `aegis-owner-admin`, `aegis-agent-admin`,
  `aegis-interaction-domain-admin`) resolves only when the peer's
  canonicalized `/proc/<pid>/exe` appears in that scope's executable
  allowlist — previously any same-uid process could claim the portal scope
  by name and stream the screen with no consent. Identity read failures
  fail closed, refusals answer
  `scope 'X' is not available to this process` and are journaled as
  privacy-minimized `ScopeClaim` entries, and the `[agent] lockdown`
  exemption now requires the same identity match instead of the name
  alone. Compiled-in allowlists map `aegis-portal` to
  `xdg-desktop-portal-aegis` and the admin scopes to the `aegis` CLI in
  the usual prefixes; the new additive `[ipc.scope_executables]` config
  table replaces them per scope (absent scopes keep the compiled-in
  defaults, an empty list refuses every claim) and follows live reload.
  Anonymous connections and paired agents are unaffected.
- A persistent, non-interactive recording indicator (ADR-0128). While at
  least one capture stream is live, trusted shell chrome shows a pill with
  a recording marker and the localized live stream count — above
  fullscreen windows too, where the status HUD steps aside — and it
  renders into the ordinary desktop composite, so it is visible inside
  the recording itself, matching GNOME. The count mirrors the runtime
  stream registry into `SystemStatus.capture_streams` on every start,
  stop, disconnect, and stream ending.
- `PickKind::Output` and connector-carrying output picks (ADR-0128, IPC
  protocol 29). `PickTarget { kind: Output }` drives the picker chrome in
  an output mode: the output under the cursor is highlighted and a click
  or Enter answers `PickResult::Output { connector: Some(..) }` with the
  clicked connector, hit-tested against the model's output rects; Escape
  cancels as usual. `PickResult::Output` gains an additive optional
  `connector` field, so the window-mode whole-output answer (Enter, or a
  click on empty desktop) keeps its exact legacy `{"type":"Output"}`
  wire shape in both directions.

### Changed

- Window streams no longer crop the desktop frame (ADR-0127). What a
  `StreamTarget::Window` stream delivers changed semantics: previously the
  window's rectangle of the composited frame (foreign pixels included
  whenever the window was occluded, minimized, or on another workspace,
  and nothing at all when the window left the visible set), now the
  window's own offscreen-rendered content in every one of those states.
  Wire shape, pacing throttle, geometry-renegotiation contract, and
  per-window one-shot `CaptureWindow` behavior are unchanged.
- Stream pacing is now damage-driven with a one-second liveness tick
  (ADR-0126), replacing the forced max-fps cadence of ADR-0052. A stream
  captures from every real damage-driven composite whose interval has
  elapsed but never forces a frame at its cadence; on a static desktop it
  forces at most one presentation per second (plus one immediately after
  start), so recording an idle screen costs roughly 1/60th of the former
  rendering while consumers such as OBS simply see a sparse frame stream.

### Fixed

- A hotplug or a config-driven mode change no longer leaves live streams
  delivering frames at the stale geometry: the `take_resize` path now
  runs the same per-stream geometry reconciliation as the swapchain
  rebuild path, freezing affected streams with `StreamGeometryChanged`
  and ending streams whose connector disappeared.
- Pointer movement stuttered badly while the dock popped up or its
  magnification wave ran. The panel's live-animated glass bounds fed the
  backdrop capture cache key, so every animation frame invalidated the
  desktop capture and forced a full offscreen scene re-render plus blur and
  liquid-glass recompute on top of the ordinary composite; the heavy frames
  missed vblank, and the cursor — which rides composite commits while
  chrome owns the pointer — visibly stepped at the collapsed frame rate.
  A glass body can now declare an animation-stable capture footprint
  (`LiquidGlassRegion::capture_bounds`), and the dock declares the envelope
  containing its reveal morph and fully magnified spring wave. Animations
  now rebuild only the effect composite from the still-valid capture; the
  scene capture is re-rendered solely when the desktop content under the
  footprint actually changes.
- Chrome surfaces no longer leave stray bright controls behind while
  fading out. The command panel's sliders, scrollbar thumbs, and themed
  status and tray icons, and every overview label, used to stay fully
  opaque through the close animation and pop out at teardown, because
  the fade was hand-baked per color and those elements drew through
  paths the baking never reached. Fades now run through a single
  frame-scoped opacity switch in lens (optics ADR-0068) that every draw
  command honors — text, icons, raster images, sliders, and scrollbars
  included — applied per surface or per staggered section (ADR-0123);
  the per-color fade helpers (`themes::faded` and friends) are removed.

- A cursor theme that resolved on the filesystem but contained no SVG
  cursors — the common case for conventional Xcursor binary themes such as
  Adwaita or Bibata, since only `cursors/<name>.svg` is read — was announced
  in the log as `using SVG theme ...` while every shape silently fell back
  to the bundled Aegis art. The loader now checks whether any filesystem
  source actually provides an SVG cursor and, when none does, logs an
  explicit warning that the binary theme format is unsupported and that all
  shapes use the bundled fallback.

## [0.0.26] - 2026-08-15

### Fixed

- A second concurrently running compositor could append to the durable audit
  journal (`$XDG_DATA_HOME/aegis/audit/events-v2.jsonl`) from stale sequence
  state, interleaving records whose sequence numbers then failed chain
  verification on the next start, so every later launch died with
  `aegis: audit sequence mismatch: expected ..., got ...`. Opening the store
  now takes an exclusive advisory lock held for the store's lifetime, and a
  second live opener fails fast with a clear "locked by another live
  instance" error instead of corrupting the chain. The startup error for a
  failed verification also names the journal path and how to quarantine it.
- `aegis-session` called `systemctl --user import-environment` without a
  variable list, which systemd >= 256 rejects with a deprecation warning; the
  script now passes the login environment's variable names explicitly.

## [0.0.25] - 2026-08-15

### Fixed

- Output streams stalled on a static desktop: stream frames only ever rode
  presentations, and presentations are damage-driven, so with nothing on
  screen changing a stream's readback pipeline only turned over on the
  one-second maintenance tick and delivered roughly one frame every few
  seconds (screen recording showed a frozen picture). A live stream now
  paces the main loop itself: the next due stream frame caps the idle wait,
  and reaching it forces a presentation even without damage, so consumers
  receive frames at the negotiated `max_fps` cadence regardless of damage.
- The realtime liquid-glass backdrop (Dock bar, HUD chips, menus,
  tooltips) rendered nothing at all: `LauncherBackdrop` captures start
  life invalid, and the stale-capture guard inside `recompute_effects`
  also gated the `finish_refresh` path that establishes validity, so no
  capture could ever become valid and every frame re-captured and
  discarded the scene. `finish_refresh` now marks its just-sealed
  capture valid before delegating, restoring the effect (broken in
  0a7185e).

## [0.0.24] - 2026-08-15

### Changed

- The bundled cursor theme is now the original **Aegis** theme
  (`assets/cursors/Aegis`, 34 shapes plus 71 aliases), generated in-tree by
  `scripts/prepare-aegis-cursors.py` and MIT-licensed like the rest of the
  project. It replaces the GPL-3.0-only Bibata-Modern-Ice fallback, so the
  shipped binary is MIT through and through and packaging no longer stages
  third-party cursor licenses. Theme resolution, shape coverage, and the
  hotspot convention are unchanged; users with an installed cursor theme
  see no difference (ADR-0122, supersedes ADR-0070).

## [0.0.23] - 2026-08-15

### Added

- `aegis-session` wrapper script and `aegis-shutdown.target`: a session
  entry point modeled on `niri-session`. The wrapper imports the login
  environment into the systemd user manager, starts `aegis.service`, waits
  for the compositor to exit, then stops `graphical-session.target` and
  unsets the session environment.

### Changed

- `aegis.service` now uses `Type=notify` and orders itself
  `Before=graphical-session.target`. The compositor reports readiness
  (`READY=1`) once the session environment is exported and the Wayland
  socket listens, so `systemctl --user start --wait aegis.service` and
  units ordered after the compositor can no longer race startup.

## [0.0.22] - 2026-08-13

### Changed

- Dependency hygiene: `toml` 1.x and `toml_edit` 0.25 unify the TOML
  parser stack on a single `toml_parser`/`toml_datetime`/`winnow` copy,
  and `getrandom` moves to 0.4. Unused manifest entries were dropped:
  `thiserror` (aegis-idle), `wayland-backend` (aegis-lock),
  `log`/`tracing` (aegis-logging), and `getrandom` (aegis).
- Release builds now use thin LTO with a single codegen unit and strip
  the symbol table at `opt-level` 2. Panic messages still carry
  file:line, but stripped binaries resolve no function names in
  backtraces.
- CI now also runs on pushes to `dev`, and the pre-commit hook refuses
  release-shaped commits while local Optics mode is active (the
  canonical-lockfile release rule is recorded in `AGENTS.md`).

## [0.0.21] - 2026-08-12

### Fixed

- The committed canonical `Cargo.lock` again records the workspace crates at
  the released version. The v0.0.20 tag shipped a lockfile still at 0.0.19,
  so `--locked` package builds of that source export failed.

## [0.0.20] - 2026-08-12

### Changed

- Agent operation feedback is now a semi-transparent mask plus an operation
  label over the operated read-only mirror: the applied pointer shows as an
  arrow-cursor sprite, clicks and scrolls flash a simplified mouse sprite
  with the pressed button highlighted, and the per-domain blue/purple
  identity colors, crosshair, movement trail, and click pulse are gone
  (ADR-0121).
- Agent-operated windows no longer jump above the user's own windows on
  every applied input batch; the Agent seat's keyboard focus stays per-seat
  and the global stacking order is left alone, so other windows may cover
  the operated window (ADR-0121).
- Read-only mirror windows can be moved: press-and-drag anywhere on the
  mirror's guard starts a normal interactive move without focusing the
  window or granting content input. Agent clicks stay correct afterwards
  because Agent coordinates are window-local (ADR-0121).

## [0.0.19] - 2026-08-12

### Added

- Dock tiles can be dragged across the section divider: dropping a
  transient tile inside the pinned strip pins it at the previewed slot,
  and dropping a pinned tile past the divider unpins it. The strip
  reflows around the dragged tile — and the divider moves with it — so
  the landing position is always visible.
- `Ctrl+Alt+Escape` is a compositor-owned panic chord that forces every
  open high-priority modal dialog to its safe-negative exit (consent
  prompts answer denied/cancelled, the low-battery alert dismisses). It
  is matched before chrome and client input routing, works while modal
  chrome owns the keyboard, and is deliberately not a configurable
  `[[keybind]]` entry.

### Changed

- The Dock's transient section now aggregates like the pinned strip: one
  tile per running application with every window folded in (shared
  context menu, multi-window previews, and the running stadium dot),
  instead of one tile per window. The pinned/transient section gap now
  keeps exactly one ordinary icon gap of clearance on each side of the
  divider hairline.
- High-priority modal dialogs — the capability, confirmation, secret,
  and app-picker consent prompts and the low-battery alert — no longer
  dismiss on clicks outside the panel; they leave only through their
  buttons, `Escape`/`Enter`, or the panic chord, so an accidental click
  can never silently answer a security prompt.
- The built-in four-finger vertical touchpad swipe opens the command
  panel again (down opens, up closes), reversing the ADR-0116 rebind to
  the overview (ADR-0119). The overview keeps `Super+O` and now documents
  its `Escape` dismissal; the overview gesture remains available as a
  `[[gesture]]` override (`fingers = 4`, `axis = "vertical"`,
  `action = "overview"`).
- Context menus and tooltips use new legibility-tuned liquid-glass
  roles (ADR-0120): stronger interior frost and adaptive tint, damped
  backdrop chroma, and a plate polarity pinned against the text tone,
  keeping menu text at WCAG AA contrast over busy backdrops such as
  terminals. The Dock and launcher context menus additionally measure
  their backdrop on the GPU and relax the tint again over calm,
  friendly content, so the boosted recipe is the worst-case budget
  rather than the resting look.
- The compositor's liquid-glass pass moved from `flux::LiquidGlass*` to
  the new `prism` material library (Optics ADR-0063), which provides
  per-body material overrides and the backdrop-statistics reduction the
  menu adaptation consumes; the workspace pins an Optics tag containing
  prism-rs.
- Backdrop effect caching split into capture-side and material-side
  keys: opacity fades and adaptation steps now rebuild only the
  blur/glass composite over the still-valid capture instead of
  re-rendering the scene, removing the tooltip-fade capture churn.
- Design tokens consolidated in `aegis-design`: a chrome type scale,
  the compositor scene palette (clear colors, scrims, glass tint), the
  dock palette, critical/validation emphasis colors, and chip/cell/
  application radii. Chrome components, the modal prompts, and
  aegis-lock read the shared tokens and helper factories instead of
  local literals.

### Fixed

- A Dock hover preview card came up blank whenever the previewed window
  was fully covered on the desktop: the live-preview path read the
  physical-desktop surface lists, which cull occluded windows. It now
  uses the preview-dedicated surface lists, matching the window
  switcher.
- The liquid-glass `glass_tint` participated in no backdrop cache key,
  so a color-scheme flip could leave a stale composite on screen; it is
  now part of the material-side key.

## [0.0.18] - 2026-08-11

### Changed

- The agent pairing prompt now groups the requested capabilities into
  display families ("Observe the desktop", "Control windows", …) with one
  checkbox each, expanding to per-operation detail on click, instead of
  presenting one row per operation. Operations whose first use is
  runtime-gated carry a † marker with a single legend line, and the list
  is height-capped with wheel scrolling, so broad requests no longer
  overflow the display (ADR-0088).

### Fixed

- Fix a recurring compositor crash (SIGSEGV in `text_input_focus_changed`)
  on keyboard-focus changes: seat migration moved `text_input` resources
  between per-seat lists without retargeting the record's seat, so the
  destroy path pruned the wrong list and left a dangling entry behind.
  Migration now retargets the records, and destruction prunes every seat
  list.
- Consent dialogs align their title, body, and button rows on a common
  left edge, and multi-line confirmation bodies (such as the runtime
  grant explanation) render one line per label instead of a single
  ellipsized line with missing-glyph boxes.

## [0.0.17] - 2026-08-10

### Changed

- Migrate every chrome surface to the lens single-tree placement API
  (optics ADR-0060) and promote the optics bindings to v0.0.13:
  `Frame::layer`/`OverlayOpts` are replaced by `Frame::place` with
  `PlaceOpts` over closed z bands (all former layers land in the Chrome
  band, preserving registration-order stacking), and outlined
  foregrounds are `push_style` outline atoms instead of dedicated
  widget calls (ADR-0061). Visuals are unchanged: the retired
  `OverlayOpts` 4px-gap/6px-padding defaults are carried by the new
  `aegis-design` surface helpers.

### Fixed

- Fractional-scale shm surfaces no longer repaint partially: with
  `wp_viewport` carrying the density (`buffer_scale` stays 1), surface-local
  damage was mapped to buffer pixels with `buffer_scale` instead of the
  viewport-implied factor, so both the compositor's incremental snapshot copy
  and the renderer's incremental texture upload refreshed only the leading
  portion of every alternated buffer. Visible as truncated or stale popup
  content, e.g. Chrome hover tooltips clipped mid-text on a 2× output. The
  logical→buffer factor now comes from the viewport destination when one is
  set, in both paths.
- Popups that map or unmap under a stationary cursor now trigger a pointer
  re-hit on the affected seat, and releasing a button ends the implicit grab
  with the same re-hit. A Qt menu or Chrome bubble that opens under the
  cursor previously never received `wl_pointer.enter` until the next motion,
  so the client's pointer tracking stayed on the owning toplevel and the
  first click after the menu opened was misrouted — the item did not
  activate and the menu could dismiss instead.

## [0.0.16] - 2026-08-10

### IPC

- Protocol 26 adds per-window content capture (ADR-0117):
  `Request::CaptureWindow { window }` renders one authorized window's real
  surface tree offscreen and replies with its geometry metadata plus a sealed
  PNG memfd, capturing true content whether the window is visible, occluded,
  minimized, or on another workspace; popups past the toplevel bounds are
  clipped. Authorization is fail-closed — `control`, a live lease, and an
  explicit `CaptureWindow` scope decision bounded by the scope's `windows`
  axis — with the lock/VT gate, security generation, and a pre-delivery
  window-existence recheck preserved end to end. The new
  `ActorCapability::CaptureWindow` is agent-requestable and always
  runtime-gated, so first use prompts the user.
- Protocol 27 adds workspace-directed application launching (ADR-0118):
  `Command::LaunchApp { desktop_id, placement }` launches a catalogued
  desktop entry unsandboxed and optionally places its first toplevel on an
  existing workspace by durable id or on a fresh workspace created
  directly after the current one — the window opens on its target
  workspace even while hidden, and the user's view never switches. The
  compositor matches the placement at first map by exact client pid,
  falling back to an app_id FIFO, with a 60-second TTL; placements take
  precedence over `[[window_rule]]` and remembered workspace state, and an
  off-workspace window never steals keyboard focus. `Command::Focus`
  gains the additive `reveal` flag (serde-default `true` for older peers;
  `false` raises a hidden window within its own workspace without focusing
  it), and the new `ActorCapability::LaunchApp` is agent-requestable and
  always runtime-gated, so first use prompts the user.

### MCP bridge

- New `window_capture` tool: capture one human-desktop window by id (from
  `desktop_snapshot`), returning inline MCP image content up to 32 MiB plus
  an owner-only compatibility file at `{key}.window-capture.png`. It carries
  no observation token and feeds no input path.
- New `launch_app` tool: launch a catalogued application by `desktop_id`
  (from `apps_list`) directly on the desktop, optionally placing its first
  window on an existing workspace (`workspace_id`) or a fresh one
  (`new_workspace`, with optional `workspace_label`) — placement never
  switches the user's view. `focus_window` gains `switch_workspace`
  (default true); set it false to raise a window on another workspace
  without moving the user's view or taking keyboard focus.

### Window management

- Transient windows (dialogs) now always map onto their parent's
  workspace; previously a moved or re-targeted parent's dialogs opened on
  the user's current workspace.

## [0.0.15] - 2026-08-10

### IPC

- Protocol 25 adds zero-copy dmabuf streaming to `StreamOutputStart`
  (ADR-0055): an opted-in client on an exportable (DRM) backend receives a
  per-stream offscreen capture surface whose fixed slot ring is enumerated
  once at start; presented frames are GPU-copied into free ring slots and
  delivered as slot-referenced `StreamFrame` events after the slot's
  acquire fence signals, and the consumer returns slots with
  `StreamBufferRelease`. The handshake now negotiates down to older
  clients; non-opted-in clients, window streams, and the nested backend
  keep the sealed-memfd SHM transport.

### Shell chrome

- The window/workspace overview gains a macOS-style entry point and look
  (ADR-0116): a four-finger upward swipe now opens it (downward closes),
  the workspace rail moved to the top edge and each tile live-renders its
  workspace's windows instead of a bare number, thumbnails fly in from
  their real window positions, and grid slots are assigned nearest-first
  so the picker keeps a spatial echo of the desktop. The four-finger
  vertical swipe previously opened the command panel; `Super+S` still
  does, and the old gesture binding can be restored with a `[[gesture]]`
  entry (see the Configuration Reference).
- Minimizing a window now flies it into its actual dock tile with one of
  three macOS-style effects — `genie` (the window's lower edge funnels into
  the icon first), `scale` (uniform shrink), or `suck` (accelerating
  collapse into the icon's centre) — and restoring plays the flight in
  reverse out of the same icon. The effect is selected with the new
  `[dock] minimize_animation` config key (default `"genie"`) or from the
  command panel's new Dock settings tab; reduced motion still resolves
  every flight in one frame. Previously the minimize animation targeted a
  hardcoded point above the screen's bottom edge.
- The command panel's scope is now codified (ADR-0115): the panel is the
  display-and-control surface for desktop-computer behavior — the
  daily-use domains such as sound, displays, network and Bluetooth, power,
  the session, notifications, the tray, persona, machine resources, and
  desktop preferences — not a console for compositor internals.

### Fixed

- The screenshot region selector no longer deadlocks when triggered with
  the command panel open: a held screenshot freeze now outranks modal and
  exclusive chrome presentations, so the selector renders and receives
  input, with the panel still part of the frozen snapshot.

## [0.0.14] - 2026-08-07

### Shell chrome

- The standalone System Settings application is removed. Persistent
  settings now live in the command panel (`Super+S`) as flat tabs next to
  System — one tab per available settings module — rendered in-process
  from the `aegis-settings` module library. Tab edits commit through the
  same revisioned, journaled settings transaction the IPC settings API
  uses; external IPC clients are unaffected. The `aegis-settings` binary,
  its desktop entry and icon, and the `--module` deep links are gone.
- The command panel's icon rail and System/Tray/Messages section
  switching are replaced by the tab bar plus an always-visible side
  column: the flat notification list (click-to-dismiss) over the tray
  icon grid (left-click activate, right-click dbusmenu popover).
- The command panel moves from the frosted-white SAO palette to a
  dark-glass, cyan-accent HUD visual language with corner-bracket
  accents.
- The four consent prompts — app picker, secret prompt, confirmation, and
  agent capability checklist — are now analytic Liquid Glass panels that own
  the complete chrome layer while they wait for an answer: the Dock, HUD, and
  toasts stay suppressed, and row selection follows the shared single-body
  optical focus contract instead of a structural accent fill.
- The compositor now raises a modal low-battery alert — the same
  must-be-handled glass panel treatment as the consent prompts — when the
  battery crosses a configured `[battery] warn_at` threshold (default 20%
  and 5%), once per threshold per discharge cycle. The alert never enters
  the notification queue and ignores do-not-disturb; an empty threshold list
  disables the feature.

### Agent integration

- Removed the Agent Workspaces management chrome application and its
  `chrome-agent-workspaces` Cargo feature. Agent Interaction Domain
  lifecycle is managed through the `aegis interaction-domain *` CLI and the
  `interaction_domain_*` MCP tools; the command panel's display-only Agent
  Workspaces status row remains.
- The legacy `aegis-interaction-manager` Dock pin id no longer resolves.
- The in-tree `aegis-agent` runtime removal (commit `e2d3346`) is now
  reflected across the documentation.

## [0.0.13] - 2026-08-04

### Packaging

- Regenerated the canonical Cargo lockfile for the current workspace and
  added clean remote-graph validation to CI and canonical-mode manifest
  commits. Aegis `v0.0.12` carried the pre-restructure `v0.0.11` workspace
  graph and therefore failed reproducible `cargo build --locked` package
  builds before compilation.

## [0.0.12] - 2026-08-04

### Shell chrome

- Screenshot and portal-picker selections now dim the four cutouts outside
  their rounded Liquid Glass body instead of exposing a square-cornered halo.

### Window management

- Closing or unmapping a focused transient dialog now returns keyboard focus
  to its closest live, mapped parent, including during nested dialog teardown.

### Architecture

- Added opt-in `aegis` Cargo features for the independently compiled Dock,
  Prism, Agent Workspaces, HUD, and command panel crates. Default builds keep
  the complete chrome set; custom builds can omit components and their private
  dependencies without leaving unavailable keybindings or gestures claimed by
  the compositor.
- Renamed the presentation-only `aegis-interaction-manager` crate and Rust
  identities to `aegis-agent-workspaces`, matching the existing Agent
  Workspaces product surface while reserving Interaction Domain terminology
  for the compositor security boundary. Persisted Dock pins using the former
  built-in id remain compatible, and newly created unlabeled domains use the
  default label `Agent Workspace`.
- Consolidated Actor authority and audit persistence under the module-first
  `aegis-security` boundary, and folded personalized profiles plus the VRM
  rendering backend into the feature-gated `aegis-shell::persona` domain.
  Portrait consumers share one content contract while lightweight shell
  consumers avoid the image, watcher, and scene-graph dependency set and
  `aegis-design` remains data-only.
- Renamed the shared effect-free `aegis-core` crate and Rust namespace to
  `aegis-model`, making its state and deterministic-model ownership explicit.
  Workspace and downstream source dependencies must adopt the new package and
  `aegis_model` path; no compatibility alias is emitted.

## [0.0.11] - 2026-08-03

### Shell chrome

- Dock live previews now keep one continuous pointer corridor from the
  magnified owner icon into the preview panel, so crossing the visual gap no
  longer dismisses the panel before a preview can be chosen.
- Dock previews and the window switcher now share a single-body Liquid Glass
  focus treatment: their live client pixels now follow the same analytic
  rounded silhouette as the card, selected content gains color-preserving
  optical clarity, and opaque darker siblings replace the washed-out alpha
  fade and former blue-white outlined selection treatment.
- The command panel now owns the full chrome layer while it is open or
  animating closed, matching the window switcher preview: the HUD and Dock
  stay hidden until the panel has fully closed.
- Restored continuous command-panel VRMA playback after the panel becomes the
  exclusive chrome presentation. Lock and command panel now consume one
  shared `aegis-identity` account and ordered still/VRM source contract, while
  `aegis-avatar` is limited to explicit VRM/VRMA rendering with a camera
  supplied by each caller. Static portraits remain supported, reload uses the
  same immutable source configuration in both scenes, and outer presentation
  stays local; the command panel's old blue-white procedural fallback is
  replaced by a flat warm-graphite disc, quiet amber keyline, and neutral
  initials.

### Actor-scoped Agent interaction

- Hardened Actor IPC and accessibility supervision with bounded interactive
  prompt/application/path inputs; exact normalized screenshot and wallpaper
  paths; zeroized framing, secret, and credential response copies; trusted
  owner/mode-checked `aegis-atspi` sibling execution with an environment
  allowlist; and parent-directory synchronization when creating the durable
  hash-chained audit store. Handshakes, identity files, capability lists, and
  concurrent connections are bounded and semantically validated; credential
  comparisons are constant-time and sensitive debug output is redacted.
  Per-connection writer queues are bounded with non-blocking compositor
  producers and slow-subscriber disconnect, and arbitrary refusal strings
  are reduced to payload-free categories before durable logging.

- Model Agents as authenticated Actors rather than virtual input devices
  (ADR-0102 through ADR-0104). Actor contexts now compose a credential-bound principal,
  independent observation and action capabilities, resource-filtered views,
  an Interaction Domain seat and authority boundary, sandbox resources,
  connection leases, and lifecycle cleanup.
- Added compositor-owned semantic Interaction Domain observations with durable window-root
  identities, state, declared actions, target-local bounds, and revisions.
  Short-lived random observation tokens are principal-, connection-, and
  domain-bound, single-use, and revoked on disconnect or failed precondition.
- Replaced unguarded asynchronous domain input with synchronous
  `ActInInteractionDomain` transactions. The main loop checks unchanged
  authority and semantic state, validates the complete bounded action batch,
  and returns a commit receipt; stale state aborts instead of clicking
  coordinates from an old frame.
- Split authenticated query access into explicit observation operations and
  filter window, workspace, output, Interaction Domain, and journal projections by the
  Actor's resources. Journal events now preserve the authenticated principal
  and record dedicated `ActorAction` decisions without bearer tokens.
- Added the transport-neutral `aegis-authority` policy kernel for
  `ActorCapability`, identity profiles, live bindings, semantic observation
  leases, and optimistic action validation. IPC now adapts these contracts
  instead of owning them.
- Added bounded Actor sessions with TTL, idle expiry, observation/action
  quotas, and cascading disconnect/principal revocation. Exact filesystem,
  network-origin, secret, and payment grant handles are random,
  session/principal-bound, TTL/use-count limited, and separately audited.
- Added `aegis-semantic` and the supervised out-of-process `aegis-atspi`
  adapter. Accessibility trees are window-namespaced, graph/geometry/size
  validated, revisioned, and provider-owned. The adapter correlates
  kernel-authenticated Wayland and AT-SPI process identities before exact
  title disambiguation; PID metadata is confined to a provider-only endpoint.
  Provider capabilities are system-only and the adapter refuses unsupervised
  startup.
  Semantic actions recheck live AT-SPI preconditions immediately before
  dispatch; adapter failure or stale state aborts instead of producing a
  commit receipt.
- Added `aegis-audit`, an owner-only append-and-sync event store with sequence
  and SHA-256 chain verification. Session/resource/auth/action decisions are
  durable before their IPC success response; append failure fail-stops the
  compositor, and startup requires a resolvable XDG data directory. Action
  audit retains shapes and byte counts, never observation
  tokens, typed text, values, key codes, coordinates, exact paths, origins,
  or payment details. Resource-grant refusals likewise retain only the
  operation, capability family, and resource category with a fixed reason.
- Decoupled Actor session ids from IPC connection ids and added live scope
  bindings for asynchronous effects. Resource consumption, capture delivery,
  and every stream frame now revalidate principal/named-scope revocation,
  leases, capabilities, and window target allowlists at the final boundary.
- Replaced raw command journaling with a privacy-minimized `AuditedCommand`
  projection and added explicit `CapabilityUse` operations for high-risk
  endpoints. Notification text, external ids, screenshot paths/regions, and
  synthetic-input coordinates/codes no longer enter durable events.
- Removed configurable host-network sharing and host-path mounts from
  Interaction Domain launches. Config schema 2 rejects `network`,
  `readable_paths`, `writable_paths`, and `[realm_sandbox]`; exact access must
  be mediated by a consumer of an Actor-session resource grant.
- Renamed the kernel boundary from `Realm` to `InteractionDomain`,
  `aegis-ai-workspaces` to `aegis-interaction-manager`, and the ambiguous
  `aegis-protocols` to `aegis-wayland-protocols`. Agent Workspaces remains the
  user-facing product name.
- Renamed MCP tools to `interaction_domain_*` and removed the old `realm_*`
  calls, capability spellings, CLI alias, MCP label variable, and built-in
  application id. Realm remains only in historical decisions and migration
  notes, not in executable APIs.
- IPC advances to protocol 24 for process-bound accessibility correlation.
  Protocol 23 introduced Actor sessions, exact resource grants, and
  accessibility tree/action transport; protocol 22 introduced the renamed
  Interaction Domain wire contract.
- Split the IPC server into Handler, connection, authorization, dispatch,
  writer, and test modules; separated the schema and integration-test suites,
  and extracted MCP platform and command-panel presentation implementations
  from their former monolithic source files.
- Split compositor State and protocol test groups and isolated presentation
  capture binding.
- Added local `aegis config validate` and explicit `aegis config migrate`
  commands. Schema-1 migration preserves comments, durably backs up the
  source, renames safe sandbox resource budgets, and refuses to discard
  legacy ambient network or host-path authority.

### Portal boundary

- Removed compositor FileChooser chrome, filesystem enumeration, runtime
  state, the `PickFile` IPC surface, and its built-in scope grant. FileChooser
  is now implemented by the independent portal's supervised GTK4 prompter;
  Aegis IPC advances to protocol 20 for the schema deletion.
- Added xdg-foreign-unstable-v2 exporter/importer support with 128-bit
  capability handles and lifecycle-safe transient-parent revocation, allowing
  out-of-process portal dialogs to attach to their calling Wayland windows
  without exposing file data to the compositor.

### Rendering

- Made compositor output and direct client scanout explicit primary-plane
  presentation plans. Opening the live window switcher now reclaims the
  primary plane with a full compositor frame without mutating the old
  client's fullscreen state; presentation ownership advances only after a
  successful atomic commit.
- Split KMS output, primary-plane, and cursor-plane state, inventory all plane
  roles once per probe, and track cursor allocation across hotplug. Overlay
  planes remain deliberately compositor-only until a future atomic planner can
  prove z-order, alpha, color, scaling, and synchronization compatibility.
- Direct DRM sessions now bind Flux's Vulkan physical-device selection to the
  exact KMS primary node granted by libseat. Hybrid-GPU systems fail with the
  selected card identity instead of silently rendering on a different GPU;
  `AEGIS_DRM_DEVICE` therefore selects both the display and renderer GPU.
- Linux-dmabuf feedback now advertises only format/modifier pairs that Flux
  proves sampleable and externally importable on the selected GPU. Aegis no
  longer synthesizes an unverified `DRM_FORMAT_MOD_LINEAR` fallback.
- Wired `wl_surface.set_opaque_region` through to the renderer. The server now
  carries each surface's declared opaque region on `SurfacePixels` and
  `SurfaceDmabuf`, so the blit path can use a SRC-replace write for the opaque
  sub-rectangles of ARGB buffers and skip the framebuffer readback there,
  matching the occlusion pass's notion of opaqueness. `aegis-core::dmabuf`
  gains a single `is_format_opaque` predicate as the source of truth for
  alpha-free DRM fourccs.

### Lock screen

- Added centered and cinematic lock-screen compositions with an independent
  solid-color or image background, plus the development-only
  `aegis-lock-preview` target for safe visual and interaction testing.
- Unified credential validation behind the shared lock state machine. Pending
  attempts retain and freeze their visible marks, reject edits and repeated
  submissions, and use fixed-rate feedback that continues across retry
  backoff and active authentication without depending on password length.

## [0.0.10] - 2026-08-02

### Source organization

- Moved the optional `xdg-desktop-portal-aegis` backend, encrypted Secret
  component, PAM auto-unlock helper, tests, and activation metadata into the
  independent `aegis-shell/xdg-desktop-portal-aegis` source repository while
  retaining explicit compatibility through tagged Aegis IPC dependencies.
  Core Aegis workspace builds no longer resolve portal-only PipeWire or
  cryptography dependencies.

### Avatars

- VRM avatars now render their embedded sRGB base-color textures with
  per-primitive unlit/Phong materials, UV transforms, glTF samplers,
  OPAQUE/MASK/BLEND alpha behavior, cutoff, and double-sided state instead of
  appearing as a whole-model white/gray clay render. Material and image loads
  participate in the existing transactional hot-reload replacement.
- Added XDG VRMA motion libraries under
  `$XDG_DATA_HOME/aegis/avatars/motions/{idle,actions}/`. Idle clips use a
  no-repeat shuffle bag, named actions play once before returning to idle,
  the command panel requests a random action when opened, and the lock screen
  requests `greeting` with a random-action fallback. The legacy
  `avatar.vrma` companion remains supported when no motion library exists.
- Added live reload for still images, VRM models, and VRMA motion libraries in
  the lock screen and command panel. Reloads are debounced and transactional:
  partial or malformed saves retain the last-known-good GPU resource with
  bounded retries, while an intentional deletion switches to the fallback.

### Liquid glass

- Added an SDF drop shadow cast by every glass body, plus a silhouette
  edge-absorption line, so bodies stay separated from uniform bright
  content instead of merging into white backdrops.
- Rim and lensing scale with body size; shadows and tint color are
  per-body caller parameters on the liquid-glass group, so each chrome
  component configures its own optical character (Optics ADR-0047).
- The collapsed autohide Dock indicator is an analytic glass body too, so
  the stadium handle keeps lensing, adaptive tint, and its proportional
  shadow.

### Command panel

- Redesigned the command panel from a two-panel menu into a centered
  three-surface SAO cluster: a header band, an icon rail, and a content
  panel, all in the frosted white SAO material over the unchanged dark
  blurred scrim.
- The header band pairs an identity zone (ringed avatar orb, display
  name, and account groups) with a machine zone: a thin-line chassis
  pictogram and btop-inspired live gauges for CPU (with a history
  sparkline), GPU, RAM, network, disk, and battery, sampled every two
  seconds. Gauge rows appear only when backed by real data.
- Section switching moved to a vertical icon rail with the SAO
  ring/disc selection idiom and a circular close button at its bottom.
  System quick settings now group under muted headers, the Tray grid
  derives its column count from the panel width, and the Messages list
  renders dismissible summary-plus-body cards with no row cap; all
  three sections scroll.
- Avatar textures are now circle-masked in their alpha channel across
  stills, animated VRM models, and the gradient fallback, sharing the
  lock screen's avatar sources.

## [0.0.9] - 2026-08-01

### Liquid glass

- Redesigned the analytic liquid-glass material after Apple's WWDC25 design
  language: a convex-lens rim model with magnifying refraction and chromatic
  dispersion confined to the rim band, a thin directional key light instead
  of the old broad white rim wash, luminance-adaptive pearl/smoke body tint,
  shadow-side darkening and a transmitted-light trough. The Dock's painted
  foreground layer is now minimal and borderless; the glass rim supplies the
  edge definition.
- Backdrop captures for glass regions now render at full physical
  resolution instead of quarter resolution, eliminating the low-resolution
  smear behind glass bodies.

### Lock screen

- Added animated VRM lock-screen avatars. Companion VRM Animation 1.0 clips
  retarget onto VRM 0.x or 1.0 humanoid rigs, use GPU skinning, and retain a
  head-tracking portrait crop without per-frame texture readback.

### Wallpaper

- Added explicit `image`, `video`, `3d`, and `parallax` wallpaper modes under
  the hot-reloaded `[wallpaper]` configuration table. Parallax scenes accept
  two to eight back-to-front image planes with normalized relative depth,
  displacement, and settle-time controls.
- Added continuous, frame-rate-independent pointer parallax (ADR-0092).
  Targets update only on exposed wallpaper, so crossings behind client
  windows and shell chrome interpolate between the two visible samples
  instead of snapping. Cover overscan prevents exposed edges, and
  `reduced_motion` centers and disables the effect.
- Added an original three-plane Alpine example, including alpha-separated
  assets and a ready-to-run source-checkout configuration.

### Agent capability broker and MCP production baseline

- Promoted the compositor IPC to the native agent capability broker and kept
  MCP as a replaceable northbound protocol adapter (ADR-0090). Agent
  Realms now bind to authenticated principals; lifecycle, capture, launch,
  input, and recovery reject cross-principal Realm access even when labels
  collide.
- Added stable connector instance ids, live ceiling reauthorization,
  dedicated owner/Realm/agent-admin scopes, default-on lockdown, and strict
  dangerous-operation ceiling validation. Authorization and bridge identity
  files now use crash-durable atomic replacement and memory rollback on
  persistence failure.
- Implemented only stateless MCP `2026-07-28`: side-effect-free
  `server/discover`, per-request metadata, cache hints, and complete-result
  envelopes, with no connection-level negotiation or version downgrade.
  Connector instance ids are explicit and required. The bridge uses standard
  stdio EOF shutdown, refreshed tool catalogs, aligned consent timeouts, and
  bounded frame handling. Managed Realms persist across normal connector
  restarts by default.

### Unified native command surface

- Removed the separate `aegis-cli` executable. `aegis` with no subcommand, or
  `aegis run`, starts the compositor; resource commands such as
  `aegis display`, `aegis window focus 42`, and
  `aegis workspace switch next` operate a running session through the same
  versioned IPC boundary.
- Grouped queries and mutations under display, window, workspace,
  notification, journal, Realm, permission, and system domains. Resource
  nouns list by default, `aegis events` streams session changes, and shell
  completions now target the unified executable.
- Added the flux-free, lib-only `aegis-commands` crate for parsing, IPC
  dispatch, formatting, and loopback tests. Renamed the first-party recovery
  scopes to `aegis-owner-admin`, `aegis-realm-admin`, and
  `aegis-agent-admin`.

### Idle and locking

- Added two session controls to the command panel's System section
  (`Super+S`): Lock Now locks the session immediately through the same path
  as `Super+L`, and Always On holds a session-wide idle inhibitor that
  keeps automatic dimming, locking, and display power-off suspended until
  switched off. Always On is a runtime toggle owned by the compositor; it
  is not persisted and folds into the same effective inhibitor flag as the
  connection-scoped IPC inhibitors, so neither source can clear the other.
- Added the development-only `[dev] allow_quit_while_locked` escape hatch
  (default `false`): while the session is locked, only the `quit` binding
  (`Super+Ctrl+Q` by default) still matches, so a wedged lock screen cannot
  trap a development session. This option is planned for removal before
  release; every other binding stays swallowed while locked.

### Shell and input

- Replaced the interactive top status bar with display-only HUD status
  chips (ADR-0080): system status (network, Bluetooth, battery), the
  StatusNotifierItem tray row, the clock, and the notification count on the
  left, and workspace dots in the center. The chips reserve no space, so
  tiled and maximized windows now occupy the full output; they accept no
  pointer input, so clicks fall through to windows even on tray icons; and
  each chip fades out while the cursor approaches it, honoring the
  reduced-motion policy. Fullscreen auto-hide is preserved.
- Added the command panel, a full-screen modal overlay in the Sword Art
  Online menu language — frosted white floating panels with an amber accent
  over the standard dark blurred scrim. It hosts the interactions the HUD
  gave up: quick settings (volume, brightness, Wi-Fi, Bluetooth,
  do-not-disturb, tiled layout), tray activation with host-rendered
  dbusmenu context menus, and notification dismissal. Open it with the new
  `Super+S` binding (configurable as the `command_panel` action in
  `[[keybind]]`) or a four-finger touchpad swipe down; close with the same
  binding, Escape, a scrim click, or a four-finger swipe up. Four-finger
  swipes are now compositor-owned and no longer forwarded to clients.
- Added configurable touchpad swipe bindings (ADR-0082). New defaults: a
  three-finger horizontal swipe switches to the next or previous
  workspace, and a three-finger vertical swipe cycles the current
  workspace's windows through the live window switcher until the gesture
  ends; the four-finger command-panel swipe is unchanged. A swipe latches
  its axis at 30 px and fires one step per 120 px of travel. Finger count
  and axis pairs rebind or disable through new `[[gesture]]` entries in
  `config.toml` (`workspace_switch`, `window_cycle`, `command_panel`,
  `none`), hot-reloaded alongside `[[keybind]]`. Three-finger swipes are
  now compositor-owned and no longer forwarded to clients, and gesture
  commands are journaled under the new `Origin::Gesture`.
- Split the StatusNotifierItem tray service into a shared `aegis-tray`
  crate, spawned once by the compositor and consumed read-only by the HUD
  and read-plus-command by the command panel.
- Renamed the compositor chrome crates and their user-facing identifiers
  (ADR-0081). `aegis-statusbar` is now `aegis-hud`, and its configuration
  table is renamed `[statusbar]` → `[hud]` with the same `enabled` key and
  no legacy alias. `aegis-sao-panel` is now `aegis-command-panel`, and the
  keybinding action is renamed `sao` / `sao_panel` → `command_panel`
  (aliases `commandpanel`, `panel`); the default binding stays `Super+S`.
  Update `config.toml` accordingly — the old names are rejected. The `Sao`
  design tokens in `aegis-design` keep their name as the internal codename
  of the panel's visual idiom.
- Reworked notification presentation (ADR-0083). Toasts are now a
  frameless, display-only strip at the top-right — plain floating text with
  no background panel — that captures no pointer input and disappears after
  three seconds; click-to-dismiss on popups is gone, and dismissal lives in
  the command panel's Messages section. Notification history is decoupled
  from popup lifetime: the shared queue retains entries for one hour (was
  five seconds), so the Messages list, the HUD bell count, and IPC queries
  keep working after a popup fades. The HUD's right chip is removed (the
  clock and bell moved into the left chip), and the Agent Workspaces status
  moved from the HUD to a display-only status row in the command panel's
  System section.
- Added per-window always-on-top (ADR-0084). The Dock context menu gains an
  `Always on Top` / `Not Always on Top` row next to Maximize/Restore that
  keeps the application's activated window above every normal window but
  below compositor chrome; the row targets the same window as the Maximize
  row and is unavailable for read-only mirrors and minimized or fullscreen
  windows. The flag is compositor-internal and session-scoped — no
  `xdg_toplevel` state, no configuration key, no keybind, and no
  `window_rule` action. Scripting uses the new `SetAlwaysOnTop
  { id, on_top }` IPC command (op class `SetWindowGeometry`) or
  `aegis window always-on-top <id> <on|off>`.

### Desktop portal

- Added the `org.freedesktop.impl.portal.Secret` v1 backend interface to
  `aegis-portal`, backed by an encrypted at-rest vault under
  `$XDG_DATA_HOME/aegis/secrets` (XChaCha20-Poly1305, first run creates a
  mode-0600 keyfile and unlocks automatically). Sandboxed applications
  retrieve an HKDF-derived portal secret over the request's file
  descriptor; the raw vault master key never crosses D-Bus.
- Added a transitional `org.freedesktop.secrets` (Secret Service API)
  compatibility layer to the same process so un-sandboxed libsecret clients
  keep working until portal-native secret retrieval is universal. It is
  isolated in `secret::compat` and scheduled for removal together with its
  `org.freedesktop.secrets.service` activation file.
- Added the `org.freedesktop.impl.portal.FileChooser` v3 backend interface,
  running the compositor's native file-picker chrome over the new
  user-consent `PickFile` IPC (protocol 13, fail-closed like `PickTarget`,
  no screen capture involved). `OpenFile`/`SaveFile`/`SaveFiles` all map to
  the picker; filters round-trip as the spec's `(sa(us))` structures.
  GTK stays configured as the fallback while the picker proves itself.
- Added the `org.freedesktop.impl.portal.Wallpaper` v1 backend interface.
  `SetWallpaperURI` consents through the compositor's confirmation dialog,
  then decodes and swaps the image live on the compositor main loop (new
  synchronous `SetWallpaper` IPC, protocol 17; glTF stays startup-only).
- Added the `org.freedesktop.impl.portal.DynamicLauncher` v1 backend
  interface. `PrepareInstall` consents through the compositor's
  confirmation dialog before echoing the proposed name/icon with a fresh
  install token; `RequestInstallToken` is always refused, so no install
  bypasses consent.
- Added the `org.freedesktop.impl.portal.Account` v1 backend interface.
  `GetUserInformation` answers only after the compositor's yes/no consent
  dialog (new generic `PickConfirm` IPC, protocol 16) approves sharing;
  the identity comes from `getpwuid` plus the canonical avatar locations.
- Changed the portal routing default from `gtk` to `aegis;gtk`: Aegis is
  now the default backend for every interface, with GTK as the safety net
  for the few it does not implement (Access, Print, Location, Background).
  The frontend only asks Aegis for the interfaces advertised in
  `aegis.portal`.
- Added `pam_aegis`, a PAM module caching the just-verified login password
  to `$XDG_RUNTIME_DIR/aegis-pam-token` (mode 0600, written atomically).
  Password-mode secret vaults unlock silently at login and after screen
  unlock (a watcher in `aegis-portal` consumes and deletes the token);
  the `contrib/pam/aegis-lock` stack includes it as `optional`.
- Added the masked secret prompt (IPC protocol 15 `PromptSecret`):
  password-mode vaults now unlock through compositor chrome. The
  `org.freedesktop.secrets` compat `Unlock` prompts, derives the vault key
  with the Argon2id KDF, and completes the spec's Prompt object; the typed
  password is zeroized after use.
- Added the `org.freedesktop.impl.portal.Notification` v2 backend interface.
  `AddNotification` posts into the compositor's notification queue (toast,
  command panel, HUD) carrying the application's own id as `external_id`;
  `RemoveNotification` matches `(app_id, id)` against the live queue
  snapshot and dismisses the entry.
- Added the `org.freedesktop.impl.portal.AppChooser` v2 backend interface,
  running the compositor's native app-picker chrome over the new
  user-consent `PickApp` IPC (protocol 14, same fail-closed authorization as
  `PickFile`). GTK stays configured as the fallback while the picker proves
  itself.
- Added the `org.freedesktop.impl.portal.Email` v2 backend interface,
  handing compose requests to the session mail client via `xdg-email`
  (`AEGIS_PORTAL_MAILER` overrides it); attachment fds are staged into the
  portal cache directory and passed as `--attach` paths.
- Added the stateless `org.freedesktop.impl.portal.Lockdown` backend
  interface (all flags permissive; no kiosk policy engine exists).
- Fixed every backend interface to serve the spec-mandated lowercase
  `version` property. zbus auto-PascalCased it to `Version`, which made
  `xdg-desktop-portal` skip the Aegis ScreenCast/Screenshot interfaces
  entirely (no frontend interface was ever exported for them).
- Fixed `RetrieveSecret` to deliver the secret over any caller-supplied
  file descriptor. The backend wrote with a socket-only `shutdown(2)`, which
  fails `ENOTSOCK` on the plain pipe that real clients (Chrome's
  `SecretPortalKeyProvider`, libportal) pass, so the master secret never
  reached the app and stored cookies/passwords were undecryptable. A plain
  `write_all` + close now delivers EOF for both pipes and sockets.
- Fixed concurrent secret-vault unlockers to each get their own spec
  `Prompt` object and complete from a single compositor interaction. The old
  single-flight `is_unlocking` flag returned a shared `/…/prompt/pending`
  placeholder to all but the first caller, so a second `Unlock` (or a
  `RetrieveSecret`/`CreateCollection` arriving mid-prompt) never received a
  `Prompt.Completed` signal and hung. A shared unlock coordinator now queues
  every caller behind one prompt worker that prompts once and completes the
  whole batch.
- Fixed `RetrieveSecret` on a locked (password-mode) vault to prompt for the
  vault password and then deliver the derived secret, instead of failing
  outright with `IsLocked`. Portal response code 1 (cancelled) is reported
  when the user dismisses the unlock prompt.
- Fixed `CreateCollection` on a locked vault to queue behind the same unlock
  prompt and create the collection once unlocked (replying with the spec
  prompt path), so sandboxed clients that create their default collection up
  front no longer see an empty `/` path and a silent no-op.
- Fixed `Item.Delete`/`Collection.Delete` to drop the deleted object from
  the bus, not just tombstone it in the search index. Stale paths now fail
  on later calls instead of returning the deleted item's secret.

### Graphics and performance

- Direct DRM outputs now derive their default scale from the selected mode
  and the connector's validated EDID physical dimensions. Internal
  eDP/LVDS/DSI panels and external displays use viewing-distance-aware target
  densities, rounded to quarter-step fractional scales; missing or
  implausible dimensions fall back to 100%, and an explicit `scale` in
  `[[output]]` remains authoritative.
- Added linux-dmabuf v4 feedback backed by the DRM identity of the Vulkan
  physical device selected by Flux. Mesa OpenGL clients, including Flatpak
  applications, can now select the compositor GPU instead of falling back to
  `llvmpipe`.
- Cache each member of a client's reusable dma-buf swapchain by stable buffer
  identity and wait new acquire fences on the existing Flux image. Repeated
  commits no longer re-import the same two to four GPU buffers.
- Restrict direct scanout to the formats and modifiers accepted by both Flux
  and KMS, and use the KMS out-fence as the buffer-release completion fence.
- Replace distributed redraw flags and blocking page-flip waits with an
  explicit presentation-domain state machine. Input and Wayland requests stay
  live while KMS owns a frame, redraws coalesce until every CRTC flips, and
  callback-only commits no longer force empty GPU submissions.
- Pace video wallpapers from an absolute real-time 24 fps source clock.
  Unrelated high-frame-rate clients no longer advance video playback or turn
  every client event into full-output wallpaper damage.

### Reliability

- Unified observability across every first-party process through a shared
  tracing-based subscriber. `RUST_LOG` now controls `aegis` compositor and
  command modes, `aegis-idle`, `aegis-lock`, `aegis-portal`, and
  `aegis-settings` with one filter syntax (default `info`, `warn` for
  one-shot management commands);
  `AEGIS_LOG_FORMAT=json` switches to machine-readable output, and per-request
  traffic that previously ran at `info` is downgraded to `debug`. See ADR-0079.
- Distinguish powered-off scanout, a temporarily absent output target, and
  backend/VT loss in the presentation state machine. Input remains live for
  wake and hotplug, stale input ownership cannot cross a later VT loss, and
  visual work from a targetless interval is not replayed on resume.
- Embed the default static wallpaper in the executable and reject missing
  wallpaper paths before attempting image decode. Installed builds no longer
  repeatedly try to open a build-tree-only wallpaper path.
- Make live-system IPC controls return the compositor main loop's
  authoritative apply result instead of only acknowledging that a command was
  queued. Policy clients can now retry refused hardware transitions without
  inventing local state.

### Session security and power

- Added the first-party `aegis-lock` multi-output session locker with an
  Aegis glass lock screen, locale-aware clock and date, keyboard-layout and
  Caps Lock feedback, bounded credential entry, PAM authentication, retry
  backoff, and explicit credential-memory clearing.
- Added the supervised `aegis-idle` policy client with ordered backlight dim,
  secure lock, physical display power-off, and logind suspend stages. Sleep
  delay is released only after compositor-confirmed lock readiness; input
  wakes powered-down displays behind the lock.
- Added the available Power Management page in System Settings and the
  persistent `[idle]` configuration table. IPC protocol version 12 adds
  `IdleSettings` to `SettingsSnapshot` and the atomic `SetIdle` action.
- Added `Super+L` as the default lock shortcut. The compositor remains the
  authority for exclusive lock input, idle inhibitors, output power, and an
  opaque fail-closed scene if the locker exits unexpectedly.
- Core packaging now includes `aegis-idle`, `aegis-lock`, and the
  `/etc/pam.d/aegis-lock` service profile.
- Distinguished a genuine wrong password from a misconfigured PAM stack on
  the lock screen. When PAM rejects an attempt without ever prompting for
  the credential — the signature of a missing or deny-all `aegis-lock`
  service profile — the screen now reports *Authentication misconfigured ·
  Install the aegis-lock PAM profile* instead of looping *Incorrect
  password*, which previously made every password look wrong.
- Added the `aegis-avatar` crate, an independent library for user-avatar
  loading and rendering modelled on `aegis-wallpaper`. It resolves the avatar
  from XDG-conformant locations (reusing `aegis-desktop-entries`, never
  hand-rolling `$XDG_DATA_HOME`), and produces a single circle-masked GPU
  texture. Still images (PNG, JPEG, WebP, GIF, BMP, ICO, TIFF, TGA, QOI, PNM)
  are cover-fit, analytically circle-masked, and premultiplied. VRM models
  load through `flux-scene-graph` and render offscreen into the same circular
  texture, with honest `AnimationSupport` reporting since skins/morph/animation
  are not yet in the scene graph's supported subset. See ADR-0080.
- Added user-avatar support to the lock-screen identity orb via `aegis-avatar`.
  The canonical location is `$XDG_DATA_HOME/aegis/avatars/face.*` (per the
  Aegis namespace, ADR-0066), with `~/.face` / `~/.face.icon` searched for
  compatibility. Fixed the orb's gradient leaking square corners past the
  circular keyline. VRM models render as posed 3D figures.
- Sharpened the lock wallpaper: raised the atlas cap from 2048 to 3840 px
  and reduced the defocus blur from σ 14 to σ 6 to remove the smeared look
  on high-DPI and ultrawide panels.

### System shortcuts

- Changed the default graceful-quit shortcut from `Super+Shift+Q` to
  `Super+Ctrl+Q`. `Super+Q` still closes the focused toplevel, so the new
  binding avoids the shifted-uppercase key path and frees `Super+Shift+Q`.
  The alternate `Super+Shift+Return` quit binding is unchanged.

### Agent integration

- Agent-launched windows now appear on the physical desktop as guarded
  read-only observer mirrors by default (ADR-0091), while the Agent Realm's
  independent seat remains their only input authority. A persistent subdued
  overlay names the controlling Realm, paused mirrors remain protected, and
  hovering anywhere in the window uses the standard `not-allowed` cursor.
  Physical pointer, keyboard, touch, tablet, focus, and window-control paths
  remain blocked in the compositor; guarded mirrors also prevent
  click-through to lower windows. Agent-only groups without a human observer
  stay absent from physical presentation and window snapshots.
- Added agent capability borrowing and runtime grants (ADR-0088), replacing
  config-declared `[[agent.scope]]` entries — which are removed and now
  rejected as unknown fields — with a compositor-held principal registry.
  Agents self-declare at the handshake; first contact opens a
  capability-checklist pairing prompt in compositor chrome, and the approved
  set becomes the principal's ceiling. The compositor issues a pairing
  credential the bridge persists in its data directory (`AEGIS_MCP_DATA_DIR`,
  default `$XDG_DATA_HOME/aegis-mcp`), so restarts and upgrades never
  re-prompt; a look-alike label on a different installation triggers a
  warning. A platform-owned dangerous set (closing windows, Realm capture,
  Realm input, Realm lifecycle, sandboxed launches) always prompts on first
  use with *Deny / Allow once / Allow session / Always allow*; persisted
  grants live in `$XDG_DATA_HOME/aegis/grants.json` and are journaled along
  with pairings, revocations, and renames. Manage principals with the new
  `aegis permissions` command or the Agent Workspaces application; the
  new `[agent] lockdown` configuration option strips privileged capabilities
  from unpaired connections. IPC protocol version 18 carries the pairing
  handshake, runtime-grant decisions, agent-management requests, and
  authorization journal events; `AEGIS_MCP_SCOPE` is removed and
  `AEGIS_MCP_LABEL` is added, with no compatibility aliases (ADR-0066).
- Split the scoped MCP platform bridge out of `aegis-fuji` into the
  standalone `aegis-mcp` crate (ADR-0087): the bridge is now the platform's
  standard agent access point rather than a fuji component, and the
  `aegis-fuji` crate keeps only fuji's agent runtime. The bridge binary is
  renamed `aegis-fuji-mcp` → `aegis-mcp`, its environment variables
  `AEGIS_FUJI_*` → `AEGIS_MCP_*` (no aliases), its state directory moves to
  `$XDG_RUNTIME_DIR/aegis-mcp/` (old Realm recovery records do not
  migrate), and the `realm_transfer_window` tool's `target` value `fuji`
  becomes `agent`. fuji's default MCP configuration spawns `aegis-mcp`
  with no environment overrides; pairing (ADR-0088) replaces the declared
  scope entirely.

## [0.0.8] - 2026-07-29

### Desktop portal

- `aegis-portal` is now an independent system subpackage with a private
  `/usr/lib/aegis/aegis-portal` executable. The core compositor package no
  longer owns portal activation metadata or directly requires the portal
  frontend and backend-only runtime dependencies.
- Corrected the Screenshot, ScreenCast, Request, and Session D-Bus backend
  method contracts to use the frontend-supplied object paths and synchronous
  `(response, results)` replies. ScreenCast now advertises version 3,
  supports monitor and window selection through the compositor picker, and
  advertises only the hidden cursor mode.
- Removed the incomplete Background backend, automatic background/autostart
  grants, and private ScreenCast restore-token store. Unsupported interfaces
  now route to the GTK backend; persistent ScreenCast grants remain
  unavailable until a compatible PermissionStore policy exists.
- Fixed Inhibit to use the standard idle flag (`8`), reject unsupported
  session-manager flags, bind each inhibitor to its backend Request object,
  and renew its scoped IPC lease while active.

### System shortcuts

- The full Applications launcher now uses `Super+A`. A bare `Super` tap and
  `Super+Return` no longer open it.
- Added `Super+Space` for Prism, a new compact Spotlight-style application
  search surface with live filtering, keyboard and pointer selection, and
  start-or-focus behavior.
- `Super+Shift+Q` now gracefully quits the current Aegis instance, providing
  a direct exit path during VT/DRM testing. `Super+Shift+Return` remains
  available as an alternate binding.
- Global binding matching now normalizes ASCII letter keysyms, so configured
  combinations such as `Super+Shift+Q` match the uppercase keysym produced by
  XKB.
- Added a dedicated system-shortcut reference covering global keyboard,
  pointer, quit, and direct-display VT controls.

### Desktop preferences

- System Settings now provides an editable Appearance page for color scheme,
  optional accent color, contrast, reduced motion, interface fonts, text
  scale, icon theme, and cursor theme and size. One confirmed transaction
  persists and applies the complete profile.
- The compositor now publishes one effective desktop-preference snapshot to
  chrome, cursor rendering, IPC, and portal consumers. It no longer probes
  GNOME GSettings for an icon theme; Aegis config and the documented explicit
  startup overrides have deterministic precedence.
- The Settings portal now exports `color-scheme`, `accent-color`, `contrast`,
  and `reduced-motion`, plus a curated GTK interface compatibility namespace.
  It subscribes to compositor IPC instead of parsing or polling
  `config.toml`, and emits per-key `SettingChanged` signals.
- IPC protocol version 10 adds `DesktopPreferences` to `SettingsSnapshot` and
  the atomic `SetDesktopPreferences` action.

### Application icons

- `[ui] icon_theme` now selects the freedesktop application icon theme used
  by the launcher, Dock, and themed shell symbols. The setting is hot-reloaded
  and discovers themes under `$XDG_DATA_HOME/icons` (normally
  `~/.local/share/icons`) as well as the standard system locations.
  `AEGIS_ICON_THEME` remains the highest-precedence override.
- Periodic application rescans now rasterize icons at the effective
  compositor output scale, including a `[[output]] scale` override, instead
  of falling back to the backend's native scale and replacing HiDPI textures
  with lower-resolution copies.

### Build and dependencies

- Updated the locked Optics Rust bindings and native-library requirement to
  `v0.0.7`, including the Rust 1.85 compatibility and synchronized C/Rust
  version surfaces required by canonical builds.

### Agent Workspaces

- Replaced the generic Fuji-branded status entry with Agent Workspaces. The
  permanent entry now reports no active workspaces, one Realm's own label, or
  a localized multi-Realm summary without claiming that the fuji process is
  online.
- Added an explicit partially-paused aggregate state and renamed manual
  creation to **Create Empty Workspace** because it creates a Realm without
  starting or connecting an agent. The fuji agent and MCP bridge remain
  separate out-of-process components.

## [0.0.7] - 2026-07-29

### Rendering performance

A Flatpak-installed GPU client such as osu! ran at ~100% GPU and was severely
laggy under Aegis relative to niri/KDE/GNOME on the same machine. Three
compositor-side causes were identified and fixed, bringing fullscreen-game GPU
cost in line with other Wayland compositors. (Requires Optics `v0.0.4`, to
which the locked Git dependency now points.)

- **Real dma-buf format/modifier advertising.** The `zwp_linux_dmabuf_v1`
  global previously advertised only `DRM_FORMAT_MOD_LINEAR`, which forced
  clients onto uncompressed, untiled buffers and disabled GPU
  compression/DCC. The renderer now queries the Vulkan device for the set of
  modifiers it can both sample and import (Optics `flux_dmabuf_format_modifiers`)
  and the server advertises them verbatim, with LINEAR retained as a universal
  fallback.
- **Hardware direct scanout of fullscreen client buffers.** A single
  fullscreen, opaque, dmabuf-backed toplevel covering the whole output is now
  page-flipped directly onto the DRM primary plane, bypassing the Vulkan
  composite entirely (zero compositor GPU cost). The candidate bar is fully
  conservative — any transform, clipping, mismatched size, visible software
  cursor, or shell chrome disqualifies it and falls back to compositing;
  leaving scanout forces a full redraw so the resumed composite is correct.
- **dmabuf import caching by `wl_buffer` identity.** Imported Vulkan images are
  now cached per surface keyed on the backing `wl_buffer` (plus modifier and
  size), not on `generation` (which was bumped every commit). A buffer-recycling
  client no longer rebuilds a `VkImage` and re-binds external memory every
  frame. Per-frame explicit-sync acquire fences still force a re-import
  (correctness), since a cached image has no slot to re-wait on.

## [0.0.6] - 2026-07-29

### Licensing

- The project source code is now licensed under **MIT** (was Apache-2.0).
- The bundled `Bibata-Modern-Ice` cursor theme under
  `assets/cursors/Bibata-Modern-Ice/` remains a third-party **GPL-3.0-only**
  asset (derived from [Bibata Cursor](https://github.com/ful1e5/Bibata_Cursor)).
  Its `LICENSE`/`NOTICE` in that directory are preserved and govern the asset
  only. The shipped binary is therefore a combined work under
  `MIT AND GPL-3.0-only`; distribution must keep the bundled theme's GPL
  disclosure, which the install manifest stages under
  `/usr/share/licenses/aegis/Bibata-Modern-Ice/`.
- The intent is to replace the bundled cursor theme with original MIT-licensed
  art in a future release, at which point the whole project becomes MIT.

## [0.0.5] - 2026-07-29

### Cursors

- Cursor rendering switched from binary Xcursor parsing to SVG rasterization
  via `resvg`/`usvg`/`tiny-skia`. SVG cursors from the active theme and from
  Wayland clients are rasterized at runtime; see ADR-0070.
- A full Bibata-Modern-Ice SVG cursor theme is now bundled in the binary
  (`assets/cursors/Bibata-Modern-Ice`, embedded via `include_dir`) as the
  default cursor source, so a sane pointer exists even with no
  `XCURSOR_THEME` and a bare TTY.
- **Licensing note:** Bibata-Modern-Ice is GPL-3.0. Its `LICENSE` and `NOTICE`
  are staged under `/usr/share/licenses/aegis/Bibata-Modern-Ice/` by the
  distribution packaging contract; downstream packagers must preserve that
  disclosure. The project code itself remains Apache-2.0.

### Build and dependency acquisition

- Canonical builds now resolve the Optics Rust bindings from the locked
  `v0.0.3` Git release and link system-installed C libraries through
  `pkg-config`, so CI and package builds no longer require `../optics`.
- Cross-repository development keeps an opt-in local Cargo override that can
  be activated once as the ignored project Cargo configuration.
- The full GitHub Actions job now installs Optics before testing Aegis and
  fails on checkout, native build, workspace test, or release-build errors.
- Removed the redundant development-session wrapper and its shell-only test.
  `cargo run --locked -p aegis` is the standard development entry point, and
  `AEGIS_BACKEND` is the only backend override.
- Removed `scripts/install.sh`. The distribution install contract now lives in
  the Distribution Packaging (`docs/dev/packaging.md`, later consolidated into
  [Build and Run](docs/how-to/build-and-run.md#install-manifest)) guide, which also
  documents the `aegis-portal`, `fuji`, and portal metadata the script
  omitted. Tests that need XDG discovery stage the debug binary and its
  metadata into a throwaway `mktemp` prefix instead of writing to `~/.local`.

### Wayland browser compatibility

- Browser menus now retain the correct popup grab and keyboard-focus owner.
  Firefox `xdg_popup` menus receive complete clicks, while Chromium UI
  bubbles implemented as `wl_subsurface` trees keep keyboard focus on their
  owning `xdg_toplevel` instead of closing before the button action runs.
- Newly mapped, controllable toplevels now receive keyboard focus. Activation
  configures preserve the mapped window size, and remembered application
  geometry applies only to main windows rather than same-application
  dialogs. Unsupported window-state file versions are rejected as a unit
  instead of retaining one-off migration code or replaying ambiguous state.

### Screen casting

- The portal ScreenCast stream now publishes a PipeWire output port.
  Consumers such as OBS can link the node and receive compositor frames
  instead of seeing a source with no video flow.
- ScreenCast sessions and restore tokens are bound to the application id that
  selected them. Another application cannot reuse a discovered session handle
  or restore token.

### Window resize

- Floating windows now expose an eight-logical-pixel outer resize border.
  Corner targets extend 24 logical pixels along both adjacent edges, making
  diagonal resize easier to acquire without consuming application content.

### Screenshots

- Saved screenshots now include the physical-seat cursor by default on
  nested and direct-display backends, including themed and client-provided
  cursor surfaces. Set `[screenshot] include_cursor = false` to omit it;
  output-capture and screencast IPC policy is unchanged.

### Dock interaction

- Maximized windows now collapse the Dock into its local reveal handle by
  default and gain the complete work area without requiring `autohide`
  configuration. Other visible windows collapse it only when they intersect
  its stable resting rectangle.
- Normal Dock hover, click, and pointer-capture bounds now remain fixed to
  the unmagnified panel. Icon animation no longer expands chrome ownership
  into application content, while the visual glass backdrop still follows
  the animated width.

### Configuration and maintenance

- Removed the deprecated `$AEGIS_KEYBINDS` parser and environment override.
  Versioned `[[keybind]]` entries in `config.toml` are the only key-binding
  configuration surface.
- Removed unused protocol handlers, cursor animation state, token-revocation
  scaffolding, and unused ordinary dependencies.
- Split Dock state/layout, rendering, and tests into focused modules, and
  separated status-bar rendering and configuration tests from their runtime
  modules. Popup placement and Unicode-safe label truncation now use one
  shared shell implementation across the Dock, status bar, menus, switcher,
  and feedback surfaces.

## [0.0.4] - 2026-07-28

### Input-method keyboard grab

- The input-method keyboard grab now owns the hardware key stream for its
  whole resource lifetime, not only while a `zwp_text_input_v3` field is
  active. A modifier pressed before a focus-change boundary (Super while
  Super+Tab window switching) is no longer stranded in the input method's
  XKB state, which previously caused foot to swallow subsequent
  composition. The grab forwards unconsumed keys through
  `zwp_virtual_keyboard_v1`.

### Cursor theming

- The software cursor now draws from **SVG** cursor themes instead of the
  legacy Xcursor binary format, following the same freedesktop cursor naming
  and theme-inheritance spec (`$XCURSOR_THEME`/`$XCURSOR_SIZE`, icon roots,
  `index.theme`). SVG is rasterized on demand with the pure-Rust `resvg`, so
  cursors stay crisp at any scale and HiDPI factor. The Xcursor parser is
  removed. See [ADR-0070](docs/adr/0070-svg-cursors-with-bundled-bibata-fallback.md).
- A full **Bibata-Modern-Ice** SVG theme is bundled in the binary and used as
  the universal fallback, so a standard cursor always exists — even on a bare
  TTY with no `XCURSOR_THEME` and no installed icon theme. (Bibata is GPL-3.0;
  its license ships with the theme.)
- `wp_cursor_shape` name resolution still prefers the protocol/CSS name
  (`default`, `text`, `e-resize`, ...) with legacy cursor-name aliases
  (`left_ptr`, `xterm`, ...) as fallback, matching what modern themes ship.
- `$XCURSOR_PATH` is honored for theme search roots when set.

### Overlay compositing

- Input-method popups, drag icons, and client cursor surfaces are now
  drawn above ordinary shell chrome, so a Dock or status bar can no
  longer cover the candidate panel or cursor.
- The screenshot freeze snapshot now includes protocol overlays, so the
  frozen trigger frame matches what was on screen when the selector
  opened.

## [0.0.3] - 2026-07-28

### Canonical Aegis namespace

- Standardized the compositor, desktop identity, Realm isolation, portal,
  internal runtime identifiers, and diagnostics on the `aegis` namespace.
- Renamed compositor environment variables to the `AEGIS_*` prefix and moved
  the default configuration path to `$XDG_CONFIG_HOME/aegis/config.toml`.
- Renamed the fuji MCP server to `aegis`, its public tools to
  `mcp__aegis__*`, and its desktop skill to `aegis-desktop-realm`.
- Removed legacy namespace aliases. Existing environment, MCP, permission,
  and skill configurations must use the canonical Aegis names.

### Borderless window decoration policy

- Aegis now negotiates compositor-owned decorations by default, so
  decoration-aware Wayland clients such as foot omit client-side title bars.
  Window movement, resizing, closing, and state controls remain available
  through compositor gestures, invisible borders, the Dock, and other shell
  surfaces.
- Added the live-reloadable `[ui] window_decorations` setting. Its default is
  `"borderless"`; set it to `"client-side"` when application-drawn frames are
  preferred.
- Removed the dormant server-side title-bar chrome component and its unused
  window-action plumbing.

### Wayland client stability and responsiveness

- Input-method candidate popups now follow the focused text surface when its
  window moves, instead of retaining the caret's old compositor position.
- Input-method preedit and commit transactions now continue to the focused
  application when their serial references an older text-input state, as
  required by `zwp_input_method_v2`; this prevents intermittent missing
  preedit in clients such as foot.
- Compositor-owned overlays, including the launcher, overview, and screenshot
  selector, now intercept key sequences without faking a Wayland keyboard
  focus change. Input-method preedit and commits therefore remain active in
  focused applications such as foot, and each key release follows the route
  that received its matching press.
- Minimizing a focused window now updates keyboard, text-input, selection, and
  shortcut-inhibition focus together; rebinding a `wl_keyboard` resource also
  restores the seat's existing focus and modifier state.
- Fixed a compositor crash when an input method destroyed a keyboard resource
  while virtual-keyboard modifiers were being forwarded.
- Chromium-based Wayland clients now fall back to the compositor's working
  surface frame callbacks instead of receiving incomplete presentation-time
  feedback, avoiding severe browser sluggishness.
- Nested sessions now release their canvas and Vulkan surface before tearing
  down the host display, preventing shutdown-order crashes.

### StatusNotifierItem interoperability

- StatusNotifierItem registration now replies before reading the item's
  properties, preventing synchronous tray clients and input methods from
  timing out or deadlocking during startup.

### Wallpaper and frame pacing

- Animated rendering remains capped at 60 frames per second on high-refresh
  outputs to avoid unnecessary full-resolution wallpaper GPU work.
- The built-in 3D wallpaper model is now opt-in. Set
  `AEGIS_WALLPAPER_MODEL=builtin` to enable it, or set the variable to a `.glb`
  path to use a custom model.

### Smart Dock visibility

- Maximized windows now collapse the Dock into a centered translucent capsule.
  Hovering near the capsule reveals the Dock; the rest of the bottom edge stays
  client-owned.
- Fullscreen windows remove the Dock, capsule, hover target, and status bar
  until fullscreen ends. Maximized windows keep the status bar visible.
- IPC protocol version 8 adds explicit `available`, `maximized`, and
  `fullscreen` space-use transition events.

### Window switching

- Holding `Super` while using `Tab` or `Shift+Tab` now presents live previews
  of every visible window and highlights the focused selection until `Super`
  is released.
- Global shortcut releases are consumed with their matching presses, so the
  newly focused client no longer receives a stray Tab release.

### Status bar and tray

- Removed the active-window title and icon from the left side of the status
  bar.
- The tray now displays only applications that explicitly register a
  StatusNotifierItem. Ordinary windows such as Chrome and foot no longer
  appear as synthetic tray entries.

## [0.0.2] - 2026-07-28

### Wayland input methods and browser stability

- Added host-side Wayland input-method support through
  `zwp_input_method_manager_v2`, `zwp_virtual_keyboard_manager_v1`, keyboard
  grabs, virtual-keyboard forwarding, and compositor-positioned candidate
  popups. Native Wayland applications continue to use
  `zwp_text_input_manager_v3`; privileged input-method globals are hidden
  from Realm clients.
- Fixed `wp_viewport.set_source(-1, -1, -1, -1)` decoding. The protocol
  transports `-1.0` as the 24.8 fixed-point value `-256`; treating the wire
  value as integer `-1` disconnected Chromium-based clients with an invalid
  viewport error.

### Device defaults

- Touchpads now use natural scrolling by default.
- Direct display sessions now select the highest-pixel mode at its highest
  refresh rate when no output mode is configured. A configured resolution
  without an explicit refresh rate also selects its highest available rate.

### Smart Dock visibility

- The Dock now hides automatically when a visible window is maximized and
  returns when the pointer reaches the bottom edge. Fullscreen windows use a
  stricter lock that keeps the Dock hidden and disables its hover trigger
  until fullscreen ends.

### Client surface compositing

- Fixed client-side title bars, popup-internal surfaces, and other
  above-parent `wl_subsurface` content from lower windows rendering over a
  foreground window. Physical output, overview thumbnails, and directed
  Realm capture now composite each toplevel and its complete surface tree as
  one z-ordered unit while preserving mixed shm and dma-buf order.

## [0.0.1] - 2026-07-27

### Release v0.0.1 Preparation & Installation
- Added automated release installation script `scripts/install.sh` supporting user (`~/.local`) and system prefix installations.
- Configured systemd user service (`aegis.service`), desktop entry (`io.github.ming2k.aegis.Settings.desktop`), icons, and XDG portal D-Bus definitions.
- Enhanced GitHub Actions CI workflow (`.github/workflows/ci.yml`) to validate workspace-wide tests, clippy, and release builds.

### System Settings and compositor application boundaries

- Renamed the standalone settings product to **System Settings**. Its Cargo
  package and executable are now `aegis-settings`, its Wayland application id
  is `io.github.ming2k.aegis.Settings`, and its desktop file is
  `io.github.ming2k.aegis.Settings.desktop`
  ([ADR-0059](docs/adr/0059-first-party-application-installation-and-development-staging.md)).
- Added a private first-party application staging prefix for development.
  `scripts/dev.sh` builds, stages, and starts one integrated nested or
  explicit DRM session. It exposes System Settings through standard `PATH`
  and `XDG_DATA_DIRS` discovery instead of a compositor-only source-tree
  fallback.
- Split persistent settings modules and their IPC application host into the
  `aegis-settings` crate.
- Removed the remaining `aegis-control-center` compatibility host. Immediate
  controls now live in the status bar; Realm lifecycle and authority
  management remain in `aegis-ai-workspaces`
  ([ADR-0060](docs/adr/0060-statusbar-system-controls-and-live-system-ipc.md)).
- Removed the independent `aegis-quick-settings` crate, built-in application
  identity, and launcher entry. IPC protocol version 7 adds a shared
  `SystemStatus` snapshot, typed `SystemAction` controls, change events, and a
  scopeable `SystemControl` operation so external clients use the same runtime
  control path as compositor chrome. The reference CLI exposes that path
  through `aegis-ctl system`.
- The status bar notification panel no longer uses the Control Center name.
  Its audio, network, and notification controls open one status-and-controls
  panel, while the Fuji indicator opens AI Workspaces directly.
- Development installations must remove the obsolete
  `io.github.ming.aegis.ControlCenter.desktop` file. The former
  `aegis-control-center` application binary, crate, stale `aegis-ctl-center`
  fallback command, built-in identity, and old application id have no
  compatibility aliases.

### Atomic configuration persistence

- Added a path-bound `aegis-config::ConfigStore` and typed `ConfigEdit`
  operations for dock pins, touchpad profiles, and output settings. Every
  programmatic edit now preserves unrelated TOML, validates the complete
  resulting schema, and uses a flushed same-directory atomic replacement.
- Routed all compositor-owned configuration writes through one serialized
  worker, preventing rapid dock and System Settings edits from losing one
  another while keeping authorization and live-state application outside
  `aegis-config`.

### xdg-desktop-portal backend (Phase 3A): Background, Inhibit, ScreenCast persistence

- `aegis-portal` now serves `org.freedesktop.impl.portal.Background` v1 and
  `org.freedesktop.impl.portal.Inhibit` v1, upgrades
  `org.freedesktop.impl.portal.ScreenCast` to v2, and emits
  `SettingChanged` when `[appearance] color_scheme` changes
  ([ADR-0053](docs/adr/0053-portal-session-services-and-grants.md)).
  `ass.portal` lists the two new interfaces.
- Background: requested `background = true` is granted and recorded per
  app_id; `autostart = true` copies the application's desktop file into
  `$XDG_CONFIG_HOME/autostart/` (reported `false` when no desktop file
  exists), and `autostart = false` removes it.
- Inhibit: flag 4 (idle) is served through a new connection-scoped,
  fail-closed `SetIdleInhibit` IPC op — `control` capability plus an
  explicit `IdleInhibit` op in the built-in `aegis-portal` scope, which now
  grants exactly three operations. The compositor keeps a per-connection
  registry on the main loop and folds it into a surfaceless global
  inhibitor in the Wayland idle machinery; disconnecting releases it.
  Flags 1/2/8 (logout, user switch, suspend) are logged and ignored — they
  need a session manager ass does not have — and `QueryEndResponse` is
  declared but never emitted. An application's inhibits are released when
  its bus name vanishes or the portal restarts.
- ScreenCast v2: `persist_mode` 1 (token in memory) and 2 (token persisted)
  are accepted; `Start` returns a `restore_token`, and a valid token
  presented to `SelectSources` restores the cast with no further check.
- Portal-owned grants persist as JSON under `$XDG_DATA_HOME/aegis-portal/`
  (`background.json`, `screencast-tokens.json`, mode `0600`, atomic
  writes); delete `screencast-tokens.json` to revoke persisted casts.

### Wayland protocol fixes

- Fixed `zwp_pointer_gestures_v1` FFI struct layout in `aegis-compositor`: corrected opcode order to `get_swipe_gesture` (0), `get_pinch_gesture` (1), `release` (2), and `get_hold_gesture` (3). Previously, `destroy` was placed at opcode 0, which caused GTK3 and GTK4 applications (such as GIMP and `gtk3-demo`) to destroy the gestures manager upon binding swipe gestures and crash with Wayland protocol error `Error 22 (Invalid argument)`.

### xdg-desktop-portal backend (Phase 1)

- New `aegis-portal` binary: a standalone, D-Bus-activated xdg-desktop-portal
  backend that bridges the portal interfaces to the compositor's scoped IPC
  (ADR-0051). It serves `org.freedesktop.impl.portal.Settings` v1
  (`org.freedesktop.appearance color-scheme`, read from the new
  `[appearance] color_scheme` config key) and
  `org.freedesktop.impl.portal.Screenshot` v1 (non-interactive; pixels come
  from `CaptureOutput` over sealed-memfd IPC and are delivered as `file://`
  URIs under the portal cache directory). Interactive screenshot requests
  fail with response code 2 until Phase 3.
- The compositor grants the backend a new built-in owner-only IPC scope
  `aegis-portal` limited to exactly the `CaptureOutput` operation; no user
  configuration is required.
- New integration files under `contrib/`: `xdg-desktop-portal/portals/ass.portal`,
  `xdg-desktop-portal/aegis-portals.conf` (`default=ass;gtk`, so UI-driven
  portals fall back to the GTK backend), and
  `dbus-1/services/org.freedesktop.impl.portal.desktop.ass.service`. Install
  and verification steps are in
  [How to Install and Verify the Portal Backend](docs/how-to/portals.md).

### xdg-desktop-portal backend (Phase 2): ScreenCast

- `aegis-portal` now serves `org.freedesktop.impl.portal.ScreenCast` v1
  (monitor sources, no persistence, no cursor capture), so portal-aware
  applications — browser `getDisplayMedia()`, OBS-style recorders — can cast
  the screen through the standard portal path. Each started cast republishes
  the compositor's output frames as a PipeWire producer stream
  (`aegis-portal-screencast`, raw `BGRx` video at up to 30 fps); a running
  PipeWire session is required. Interactive source selection remains Phase 3.
- The compositor IPC grows to protocol version 5 with scoped output-frame
  streaming ([ADR-0052](docs/adr/0052-scoped-output-frame-streaming.md)):
  `StreamOutputStart`/`StreamOutputStop` plus pushed `StreamFrame` events
  whose pixels travel as sealed memfds, reusing the one-shot capture blob
  channel. Authorization matches `CaptureOutput` (`control` capability plus
  an explicit `StreamOutput` scope op); the built-in `aegis-portal` scope now
  grants exactly those two operations. Delivery is backpressured (a bounded
  two-frame lane per stream, excess frames dropped and counted), pauses
  while the session is locked or the seat is inactive, and ends on scope
  revocation, lease expiry, or output-geometry changes.

### Session environment for portals and Flatpak

- The compositor now publishes `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE=wayland`,
  and `XDG_CURRENT_DESKTOP=ass` once its Wayland socket exists, and exports
  them to the D-Bus activation environment and the systemd --user manager
  (`dbus-update-activation-environment --systemd`). D-Bus-activated services
  such as xdg-desktop-portal and `flatpak-spawn` helpers now see the session,
  fixing Flatpak applications that previously failed to launch. Nested
  development sessions skip the export so the host session is unaffected.
- Launched applications now inherit `DBUS_SESSION_BUS_ADDRESS` and
  `XDG_CURRENT_DESKTOP`; the launcher's environment whitelist previously
  dropped both.
- The packaged `ass.service` now binds to `graphical-session.target`, so
  D-Bus-activated session services start and stop with the compositor.

### Screenshot selector: frozen frame and explicit confirmation

- The interactive screenshot selector (Print key) now freezes the screen at
  the trigger frame: the whole frame — desktop scene and chrome (dock,
  status bar, toasts) — is snapshotted into an offscreen image when the
  selector opens, and only the selector itself renders on top of that
  snapshot until it closes, so background window updates and live chrome
  no longer leak into the shot.
- Releasing the pointer after a drag no longer saves immediately. The
  selection stays on screen with a confirm hint; Enter/Space saves, Escape
  cancels, and a new drag replaces the staged selection (niri-style flow).

### fuji (宓姬): rename and self-contained agent runtime

- Renamed `ass-neenee` to `aegis-fuji` and its `ass-neenee-mcp` binary to
  `aegis-fuji-mcp`. The environment variables are now `ASS_FUJI_*`, the default
  scope is `fuji`, the default Realm label is `Fuji`, and bridge state moved
  to `$XDG_RUNTIME_DIR/aegis-fuji/`. The `realm_transfer_window` tool's
  `target` value `neenee` is now `fuji`; all other MCP tool names and schemas
  are unchanged. Realm recovery records under the old directory do not
  migrate. fuji is named after Lady Fu (宓妃) of the *Luoshen Fu*.
- Added fuji's own agent runtime in the same `aegis-fuji` crate, with the
  `fuji` CLI:
  streaming Anthropic and OpenAI-compatible providers, the agent loop,
  built-in file/shell/image tools, an stdio MCP client, JSONL sessions,
  `SKILL.md` discovery, and a per-tool allow/ask/deny permission policy. The
  agent is self-contained in this workspace: it no longer depends on
  `../praxion` or any external agent product, and reaches the desktop only
  through `aegis-fuji-mcp` (ADR-0050).
- Renamed the shipped skill path to `integrations/fuji/skills`; the
  `ass-desktop-realm` skill itself is unchanged for fuji wording.

### User-owned Dock defaults

- An unconfigured Dock now starts with only the `Applications` tile; running
  applications remain transient until the user selects `Keep in Dock`.
  Automatic population remains available as an explicit configuration opt-in.
- Dock menu requests now preserve explicit pin and unpin intent. Unpinning an
  automatically selected application no longer pins it by mistake, and the
  first manual edit preserves the other visible automatic selections.

### Standalone modular Control Center

- `aegis-ctl-center` is now a standalone Iris/Lens Wayland application with
  a stable desktop entry and deep links for `display`, `mouse`, `touchpad`,
  `keyboard`, `appearance`, `power`, `users`, and `window-rules`. Launcher and
  status-bar activation use the ordinary external application path. Immediate
  live controls remain compositor chrome, while AI Workspace management is a
  separate compositor-owned surface.
- Settings pages use a KCM-inspired contract: stable metadata, categories,
  search keywords, apply policy, authoritative snapshot updates, and typed
  intents. Display and touchpad are editable. The other domains expose honest
  unavailable pages until their authoritative services exist.
- IPC protocol version 4 adds revisioned settings snapshots,
  `GetSettings`, `SettingsChanged`, confirmed `Settings` transactions, and
  settings mutation-journal entries. Display and touchpad edits are validated,
  persisted, applied on the compositor main loop, and acknowledged only after
  completion; stale editor revisions fail without overwriting newer state.

### fuji Agent Realm integration

- Added `aegis-fuji` and its `aegis-fuji-mcp` stdio server, which connect the
  fuji agent to ASS without duplicating provider, credential, session, or
  agent-runtime policy in the compositor.
- Added scope-aware desktop tools plus a bridge-managed Agent Realm lifecycle:
  XDG app discovery and sandboxed launch, optimistic authority transfer,
  pause/resume, directed PNG capture with MCP image content, bounded Realm-seat
  input, crash recovery, and fail-closed revocation to the human Realm.
- Added the `ass-desktop-realm` fuji skill and configuration/reference
  guidance for an observe-operate-verify workflow. Realm ids are never model
  arguments, and one per-scope process lock prevents concurrent bridge owners.
- The synchronous ass IPC client now supports applying read/write timeouts
  before a scoped handshake, allowing async adapters to bound stalled local
  IPC without hanging the connector.
- Added `aegis-fuji-mcp smoke`, a live reversible acceptance check that reads
  start and completion notifications back from compositor state, verifies a
  temporary Agent Realm through active/paused/active transitions, leaves time
  for visual inspection, and confirms revocation. Existing managed Realms are
  preserved.
- The status bar now shows a persistent, state-colored Agent Realm indicator;
  clicking it opens Control Center directly on AI Workspaces, where Realm id,
  state, controlled-window count, pointer/keyboard/touch seat capabilities,
  and lifecycle controls are visible.
- Successfully applied Agent Realm input now has compositor-owned visual
  feedback distinct from the user's XDG cursor: a labeled circular crosshair,
  movement trail, click pulse, scroll/keyboard state, and a background-
  operation fallback. It omits key contents, hides on lock, clears on
  revocation, and is excluded from directed Realm capture. The optional
  `smoke --input-window <id>` probe verifies a real non-clicking pointer move
  through the journal and restores the selected window to the human Realm.
- Notification toasts now use a bounded two-line layout, so long agent titles
  and bodies stay inside the visible card instead of overflowing its bounds.
- Fixed two Wayland lifecycle faults exposed by live Realm smoke testing:
  `wl_data_device.release` now has its required v2+ dispatch slot, and cursor-
  shape constructors remain protocol-valid when seat capabilities are withdrawn
  in the same dispatch cycle. Realm revoke no longer crashes the compositor,
  and immediate create/pause no longer disconnects ordinary desktop clients.

### Command-line tool renamed to `aegis-ctl`

- The reference IPC client has been renamed from `ass-ctl` to `aegis-ctl`
  to align with the workspace's spelled-out naming convention
  (`aegis-ctl-center`, `aegis-backend`, `aegis-config`). The installed binary,
  the crate, the library, the module path, and the IPC scope constant
  `LOCAL_REALM_ADMIN_SCOPE` (now `"aegis-ctl-realm-admin"`) all follow.
- The CLI is now built with `clap` derive. `--help` / `-h` / `--version`
  are recognized on every subcommand; help is per-subcommand
  (`aegis-ctl realm transfer --help`); shell completions for bash, zsh,
  fish, PowerShell, and elvish are generated by
  `aegis-ctl completions <shell>`.
- Realm commands are grouped under a single `realm` subcommand instead of
  the flat `realm-*` namespace. The `realms` list command is now
  `realm list`. Migration map:

  | Old                                | New                                |
  |------------------------------------|------------------------------------|
  | `ass-ctl realms`                   | `aegis-ctl realm list`           |
  | `ass-ctl realm-create [label]`     | `aegis-ctl realm create [label]` |
  | `ass-ctl realm-pause <id>`         | `aegis-ctl realm pause <id>`     |
  | `ass-ctl realm-resume <id>`        | `aegis-ctl realm resume <id>`    |
  | `ass-ctl realm-transfer <w> <r>`   | `aegis-ctl realm transfer <w> <r>` |
  | `ass-ctl realm-launch <r> <app>`   | `aegis-ctl realm launch <r> <app>` |
  | `ass-ctl realm-capture <r> [path]` | `aegis-ctl realm capture <r> [path]` |
  | `ass-ctl realm-revoke <r>`         | `aegis-ctl realm revoke <r>`     |

- The `--region x,y,w,h` flag is now scoped to `screenshot` and
  `realm capture` only, instead of being a global flag with a runtime
  allowlist. Passing it to any other subcommand is now a usage error
  caught at parse time.
- `set-geometry` accepts negative coordinates positionally
  (`aegis-ctl set-geometry 1 -20 30 800 600`); no `--` separator needed.
- Errors are now typed (`thiserror`-backed `CliError`); exit codes are
  unchanged (0 success, 1 runtime failure, 2 usage). Library callers that
  matched on the previous `Result<_, String>` must switch to
  `Result<_, ass_control::CliError>`.

### Shell component crates

- The dock and the Control Center moved from `aegis-shell` modules into
  their own crates, `aegis-dock` and `aegis-ctl-center`, fulfilling the
  promotion path deferred in ADR-0021. `aegis-shell` keeps the `Chrome`
  host, the shared contract, and the remaining components; the `ass`
  binary remains the composition root that registers every component.
  See ADR-0044.
- The shared chrome contract no longer names component-specific types:
  `Chrome::update_app_catalog` now receives one `AppCatalog` snapshot
  (applications, resolved pins, and an `IconSet` of borrowed icon
  textures) that `Shell` owns, seeds into every registered component,
  and replaces through `set_app_catalog`.
- Application match keys (`StartupWMClass`, desktop-id stem, icon name)
  are unified on `Entry::match_keys` in `aegis-core`, replacing a
  binary-local helper. No user-visible behavior change.

### Status bar crate and StatusNotifierItem tray

- The top status bar (`HudBar`) moved from `aegis-shell` into its own
  crate `aegis-statusbar`, with the component type renamed
  `HudBar` → `StatusBar`. `aegis-shell` exposes `HUD_HEIGHT` as a `pub
  const` (consumed by `Toast` for its top margin) and no longer carries
  any status-bar code. The bar's `[statusbar] enabled` configuration
  flag is the first per-component enable switch; it defaults to `true`
  so an unconfigured session keeps the bar. See ADR-0045.
- ass now ships a real StatusNotifierItem (SNI) system tray: the
  compositor runs as the session's `StatusNotifierWatcher` + Host on
  the session D-Bus and renders registered items' icons in the bar's
  tray row. Items that expose a dbusmenu `Menu` object path get a
  compositor-rendered right-click popover (label rows, separators,
  checkmark/radio toggles, submenu navigation, `Event("clicked")`
  activation); items without one fall back to `SecondaryActivate`. The
  tray row folds open-window cells and SNI cells into a five-slot
  budget with a `+N` overflow indicator.
- The implementation adds the workspace's first `zbus` dependency
  (`zbus` v5 with `default-features = false` + `async-io` +
  `blocking-api`), running on two dedicated `std::thread`s behind
  `Arc<Mutex<_>>` and `mpsc`. No async runtime enters the dependency
  graph; `cargo tree -p aegis-statusbar` shows no `tokio`, `async-std`,
  or `smol`. Without a session bus, the SNI tray silently stays empty
  and startup is unaffected.

### Control Center display settings

- Control Center now exposes connected outputs, advertised resolution and
  refresh-rate modes, fractional scale, primary-output selection, and
  right/left/above/below or custom-coordinate extended layouts. The same
  `[[output]]` configuration remains the source of truth; edits use an atomic
  comment-preserving replacement and nested sessions present a read-only,
  host-managed display summary.
- Direct DRM mode changes now apply live through the hotplug reconciliation
  path after the in-flight page flip retires. Surface resize or recreation,
  server output advertisement, input extent, and Control Center status then
  converge on the selected mode without a restart or cable replug.

### Clipboard and screenshots

- Interactive screenshots now remain available as mode-`0600` PNG files and
  are also published to the physical human seat's clipboard as `image/png`
  and `text/uri-list`. IPC and Realm captures remain side-effect-free and do
  not modify the physical clipboard.
- Added compositor-owned, per-seat clipboard selections with immutable offer
  snapshots, bounded retained data, and background fd transfer. Agent Realm
  selections remain isolated from the physical human seat.
- Removed the optional X11-style Primary Selection protocol and its unused
  data-control placeholder. Selecting text no longer mutates a second global
  channel; standard explicit copy, cut, and paste are unaffected.

### AI Workspaces and independent input Realms

- Added first-class Realms with durable principals, independent Wayland
  seats, interaction groups, atomic control transfer, read-only observer
  mirrors, pause/resume, fail-closed revocation, and Realm-local virtual
  outputs. A transferred window keeps the same `wl_surface` and client
  instance; every toplevel on one Wayland client connection moves as one
  interaction group, independent of app-side multi-seat behavior.
- Overview now reserves a Realm shelf on the right. Dragging a live window
  thumbnail onto an active AI Workspace transfers its complete interaction
  group while retaining a non-interactive physical-desktop mirror. Dragging
  the mirror onto **Physical desktop** returns control. Mirrors are physical
  input barriers, preventing accidental click-through to covered windows.
  Control Center adds
  bilingual AI Workspace creation, status, pause/resume, and confirmed
  revocation controls.
- IPC protocol version 3 adds the `realm` capability, connection-bound leases,
  `GetRealms`, synchronous optimistic Realm actions and receipts,
  `InjectRealmInput`, `LaunchInRealm`, `CaptureRealm`, Realm events, explicit
  Realm scope axes, and the owner-only `ass-ctl-realm-admin` recovery scope.
  The ordered mutation journal now records both commands and synchronous
  Realm actions with real connection ids and before/after authority
  revisions; capability, lease, validation, scope, and live-state refusals
  are retained as decisions. Interaction-group operations expand scope checks
  to every affected sibling window.
  `ass-ctl` adds `realms` and the `realm-create`, `realm-pause`,
  `realm-resume`, `realm-transfer`, `realm-launch`, `realm-capture`, and
  `realm-revoke` commands.
- Each sandboxed application receives a mount-scoped Wayland listener and
  only its Realm's `wl_seat`. The randomized host pathname is unlinked and
  every pre-gate connection is dropped before application execution, while
  the private mount supports multiple Wayland connections from one
  multi-process application instance. Agent input uses target-local
  coordinates without moving physical focus, modifiers, grabs, selection,
  drag-and-drop, text input, or compositor shortcuts.
- Realm applications launch through a fail-closed bubblewrap policy with
  user, mount, PID, IPC, UTS, cgroup, and network isolation, no Linux
  capabilities, an ephemeral home, no host network or user files by default,
  a private Realm portal, and GPU render nodes without KMS card nodes.
  Mandatory cgroup v2 memory, process, and CPU controls are installed under a
  controller-delegated systemd user service. Realm pause, session lock, and
  inactive VT freeze the complete cgroup; resume continues it; revocation and
  compositor shutdown use `cgroup.kill` and reap it. `[realm_sandbox]` adds
  default and per-desktop-entry network, canonical path, and resource policy;
  changes apply to new launches.
- Directed Realm capture renders only the Realm surface graph into a bounded
  offscreen target. Optimistic revisions correlate pixels with authority
  state; a monotonically increasing security generation rejects in-flight
  work across lock, seat revocation, pause, and quick relock/unlock
  transitions. Final file/IPC delivery is authorized on the compositor thread
  after background encoding. `RealmDamaged` events expose bounded,
  virtual-output-local conservative damage for every surface or topology
  change, so observers do not poll. Screenshot and Realm-capture files use
  mode-`0600` atomic replace instead of exposing partial PNGs. IPC capture
  metadata is followed by a fully sealed PNG `memfd` over `SCM_RIGHTS`, which
  removes base64 expansion and correlates Realm pixels, logical region,
  window placements, target-local sizes, scale, and authority revision.
  The IPC writer rechecks the live scope, lock/VT security gate, Realm state,
  authority revision, and lease immediately before attaching that descriptor.

### Frame-time fixes (optics + compositor)

- Smoother frames under client updates: flux texture/buffer uploads
  (image create, `update_region`, mesh/buffer create, batched flush, and
  the dma-buf acquire-fence transition) no longer block the calling
  thread on a GPU fence — submissions are deferred and recycled lazily
  once their fence signals, so a client commit stops collapsing the
  render pipeline into a wait for all prior GPU work. On the compositor
  side, shm commits now copy only the damaged rows onto the retained
  snapshot (reusing its allocation) and same-size frames upload only the
  damage bounding box instead of the whole texture; the animation loop
  waits on the event queue with a deadline instead of a blind
  `thread::sleep` so input is processed as it arrives; a `begin_frame`
  fence/acquire timeout now skips the frame instead of rebuilding the
  swapchain; and on the nested backend, retired client buffers are
  released a few frames late instead of stalling on `device.wait_idle()`.

### Overview, window transitions, and pixel capture

- Bare-metal polish: the software cursor on DRM now loads real XDG cursor
  themes (`$XCURSOR_THEME`/`$XCURSOR_SIZE` or `[ui] cursor_theme/cursor_size`
  for sessions without them, `index.theme` inheritance, nearest-larger size
  selection, animated files pinned to their first frame), with the
  hand-drawn glyphs kept only as a no-theme fallback; `Ctrl+Alt+Fn`
  switches virtual terminals through libseat, matching the console behavior
  users expect while testing (no-op nested); VT resume now closes and
  re-opens the GPU through the seat instead of failing with
  `drm/kms error: permission denied` on the revoked fd, and the present and
  event-read paths treat a masterless fd during the switch window as a
  transient frame skip instead of a fatal error; per-connector scale
  overrides apply to the internal panel the same way as to external
  monitors, and the configured scale now drives the actual render scale,
  logical layout extent, and icon decode — not just the `wl_output`
  advertisement; pointer, touch, and tablet absolute coordinates now
  convert from the backend's native space (physical on KMS) into the
  compositor's logical space in one place in the main loop, so a
  configured scale no longer strands input in a physical-pixel dead zone;
  frame pacing no
  longer stalls on periodic work — the system-status probe (wpctl
  fork+exec) and the application/icon rescan moved off the compositor's
  frame thread onto helper threads; per-connector scale overrides apply to
  the internal panel the same way as to external monitors.

- Unified overview (M9): `Super+O` or `ass-ctl overview` opens a modal
  window/workspace picker — live window thumbnails on a shared grid, a
  workspace rail on the left, title labels, click a thumbnail to focus it,
  click a rail tile to switch workspaces, Escape or click-away to dismiss.
- Declarative window transitions (ADR-0029): non-interactive geometry
  changes (tiling layout, IPC `set-geometry`) interpolate position and size
  over 150 ms with an ease-out curve; subsurface trees move with their
  root. The window model, chrome, and IPC always report the target rect,
  and `[ui] reduced_motion` resolves every transition in one frame.
- Screenshots and scoped pixel capture (ADR-0041): `ass-ctl screenshot
  [path.png]` writes the focused output as a PNG, and the new IPC
  `Request::CaptureOutput` returns a sealed PNG `memfd` to scoped
  agents (explicit `CaptureOutput` op, never inherited; refused while the
  session is locked or the seat is inactive). Captures now copy the exact
  output frame being submitted, including its current client buffers,
  wallpaper frame, chrome, and software cursor; later scene changes cannot
  alter the immutable snapshot. This works on both nested and DRM/KMS
  backends and shows the overview grid when it is open. Default captures
  now use the XDG user Pictures directory's
  lowercase `screenshots` subdirectory, and logical capture regions are
  converted to physical pixels so HiDPI captures match the displayed region.
  Readback staging is preallocated, GPU completion is polled across frames
  instead of waited synchronously, and PNG compression and file writes run
  on a bounded capture worker instead of pausing the
  compositor frame thread. Overlapping capture requests are refused rather
  than stacking full-frame jobs.
- Per-output scale policy (ADR-0028): `[[output]]` config entries override
  the backend-reported scale per connector for mixed-DPI setups, applied
  live on reload.
- flux gains on-demand exact-frame readback
  (`Frame::request_readback`, `Surface::prepare_readback`, and
  `Surface::read_pixels_ready`) plus `flux_surface_readback_desc` for
  always-readable offscreen surfaces, and lens gains
  `lens_set_reduced_motion` so every eased widget value resolves in one
  frame under the policy.

### Dock pinning and frosted glass

- The dock now separates pinned applications from transient running ones
  with a divider: pinned apps stay on the left, unpinned running apps appear
  on the right and disappear when their last window closes. Right-click a
  tile and choose `Keep in Dock` / `Remove from Dock` to manage pins from
  the desktop; the choice is written back to `[dock] pinned` (with
  `autopopulate = false` so an emptied list stays empty).
- The dock bar, its app-name tooltip, the application menus, and the
  launcher's search panel now share one frosted-glass material — a light
  translucent tint over the compositor's backdrop blur with a bright edge —
  replacing the opaque dark bubbles.
- Dock hover polish: the running-indicator dot is centred in the flat strip
  between the icon baseline and the panel bottom so it can no longer fall
  into the rounded corners and outside the bar, and the magnification
  spring damping was raised to remove the visible jitter at variable frame
  times while keeping the macOS-style bounce.

### Per-output display policy

- `[[output]]` entries grow from scale-only into a full per-connector
  display policy (ADR-0028): `mode = "WxH[@Hz]"` requests a display mode,
  matched against the connector's advertised modes at modeset time with a
  preferred-mode fallback and a log warning when nothing matches — a changed
  mode for an already-connected monitor queues a safe live re-modeset;
  `position = { x, y }` places
  the output in the global logical layout; `primary = true` picks the
  focused output. Scale, position, and primary apply live on reload, and a
  policy removed from the file now reverts to the backend-reported value
  instead of lingering in the live output set. `transform` is parsed and
  validated (`normal`, `90`, `180`, `270`, `flipped`, …) but logs a
  deferral warning until renderer output-transform support lands.
- `ass-ctl outputs` lists the modes each connector advertises with the
  live one marked, and the IPC `GetOutputs` reply carries them as the
  additive `available_modes` field (serde-default, no protocol bump).

### Direct-display backend, session lock, and production hardening

- New DRM/KMS backend: ass drives display hardware directly from a bare TTY
  with atomic modesetting, GBM-less dma-buf scanout of Flux offscreen images,
  libinput input (pointer, keyboard, touch, touchpad gestures, tablet tools
  with pressure/tilt), libseat session and device ownership, VT switching,
  and udev hotplug with per-connector output restore. `--backend auto|drm|nested`
  (or `ASS_BACKEND`) selects the presentation target; `auto` nests under an
  existing Wayland session and drives KMS on a TTY.
- Session lock (`ext-session-lock-v1`) and idle management
  (`ext-idle-notify-v1`, `zwp-idle-inhibit-v1`): fail-closed locking with a
  secure-frame confirmation, lock surfaces per output, and idle notifications
  that honor inhibitors only while their window is visible. While locked,
  input focus, chrome shortcuts, and IPC mutations are refused.
- Explicit synchronization (`zwp_linux_explicit_synchronization_v1`): dma-buf
  client buffers carry acquire fences through Flux import and KMS `IN_FENCE_FD`,
  and `wl_buffer.release` is deferred until the presented frame retires.
- Tablet protocol (`zwp_tablet_manager_v2`): tool announce, proximity, full
  axis routing (pressure, distance, tilt, rotation, slider, wheel), tip and
  button events with click-to-focus, and pointer emulation for clients that
  do not bind the tablet protocol.
- `xdg_toplevel.set_window_geometry` frame insets are honored end to end:
  client-decorated windows place, hit-test, and receive input by their
  visible window rect, excluding shadow margins.
- Nested subsurfaces render and receive input correctly: subsurface trees
  walk recursively with per-node stacking, and pointer input routes to the
  topmost surface in the tree rather than always to the root toplevel.
- `[layout] default_tiled` starts new workspaces tiled; transient dialogs
  always float, even on tiled workspaces and during the tiling sweep.
- `[ui] reduced_motion` accessibility switch: every chrome and lens
  transition (dock magnification, launcher reveal, fades, slides) resolves
  in one frame, live on config reload.
- DRM backend resilience: the present path tolerates transient flip timeouts,
  VT-switch and hotplug races (re-modeset on resume, surface recreation when
  the modifier set changes), and exits cleanly on GPU removal instead of
  spinning.

### Animated 3D wallpapers

- The default procedural wallpaper now includes a depth-tested torus-knot
  glTF layer with an orbiting camera, moving directional light, and animated
  specular highlights. `ASS_WALLPAPER` accepts a model-only `.glb`, while
  `ASS_WALLPAPER_MODEL` overlays a `.glb` on an image or video wallpaper.
- The model renderer auto-frames scene bounds and owns one depth target per
  frame-in-flight slot. The launcher now captures image/video, 3D, and client
  layers into one quarter-scale offscreen scene and applies a frame-slot-safe
  Dual-Kawase blur every frame, so model motion and lighting stay live without
  device-wide synchronization stalls or GPU-watchdog-scale Gaussian kernels.
  Animated rendering is capped at 60 frames per second. Captures normalize
  BGRA swapchains to RGBA8 storage, and render-target transitions stay in the
  owning frame, avoiding Intel i915 hangs from invalid storage formats and
  nested one-shot submissions.

### Daily-use reliability and interaction polish

- Restored compatibility with flux's typestate frame API, so the workspace
  builds against the current renderer bindings again.
- Updated the Quick Start and `scripts/env.sh` for the unified `../optics`
  Meson build. The script now makes library test harnesses find both shared
  libraries as well as configuring the binding build directories.
- `ass-ctl` now prints query and command output instead of discarding it.
  Added `notifications`, `journal [since]`, `switch-to`, and
  `subscribe-journal`; local help also works without `XDG_RUNTIME_DIR`.
- Shell overlays own their pointer regions. Clicking or scrolling the dock,
  launcher, workspace bar, notification stack, or decorations no longer
  leaks input to a client underneath. Clicking a notification dismisses it.
- Floating windows resize from an 8-pixel inside border. Edge and corner
  grabs honor size hints and publish the xdg-shell `resizing` state. Focusing
  a window raises it, and hidden-workspace windows no longer participate in
  pointer hit-testing.
- Borderless window controls now include `Super` + left-drag to move and
  `Super` + right-drag to resize from the nearest edge or corner. Layout-owned
  windows become floating before either gesture, and compositor-owned resize
  cursors identify invisible borders and active grabs.
- Right-clicking a launcher or Dock application opens a shared context menu
  that lists every matching window and offers focus/restore, open/new window,
  minimize, and graceful close actions. The compact menu is anchored to its
  application tile instead of the pointer, and the Dock freezes its current
  magnification while the menu is open. Dock application names appear above
  their animated icons after a short hover. Multi-window minimize and close
  actions are journaled once per toplevel.
- Added the scoped IPC `Minimize { id }` command and
  `ass-ctl minimize <id>`; compositor chrome uses the same command path as IPC
  so minimization remains observable in the mutation journal.
- Added deterministic `SetWindowGeometry` IPC control and
  `ass-ctl set-geometry`, using logical coordinates and client size hints
  instead of a simulated pointer grab. Added a separate, named-scope-only
  `input` capability for target-local pointer moves, clicks, scrolls, and key
  presses. Synthetic input validates the full batch, refuses hidden,
  overlapping, or shell-covered targets, bypasses global bindings, and records
  live-state refusals in the mutation journal. Pixel capture remains deferred.
- The application catalog refreshes every five seconds, dock pins update on
  config reload, and SVG icons render through `rsvg-convert` when available.
- Application discovery now follows Flatpak-exported desktop-file symlinks,
  honors `Hidden`, `OnlyShowIn`, `NotShowIn`, executable `TryExec` checks, and
  XDG base-directory precedence. Relative XDG paths are ignored, and explicit
  `XDG_DATA_DIRS` values are no longer silently extended with system defaults.
- Icon lookup now implements `index.theme` directory, scale, size-range, and
  recursive inheritance rules, followed by `hicolor` and unthemed pixmap
  fallback. The compositor uses `ASS_ICON_THEME` when set, otherwise the host
  GTK icon theme, and refreshes cached textures when a theme, output scale, or
  symlink target changes.
- The launcher is now a full-screen, responsive application library with a
  live multi-resolution-blurred desktop, spring opening/closing motion, search,
  keyboard grid navigation, wheel/trackpad paging, and access to the complete
  application catalog instead of a fixed render cap. HiDPI icon lookup now
  targets 128 pixels, with stable colored initial tiles for missing icons.
- Configuration rejects unknown fields and invalid layout ranges. Removing
  the config restores default layout parameters instead of retaining stale
  values.
- Named IPC scopes from `[[agent.scope]]` are now enforced at handshake and
  command dispatch. Explicit unknown names are refused, and scope changes or
  removals made by hot reload apply to existing connections. The IPC socket is
  created with mode `0600`, refuses to replace non-socket paths, and cannot be
  stolen from a running server by a second instance.
- The declared minimum Rust version is now 1.88, matching `image 0.25.10`
  instead of promising an unbuildable 1.74 toolchain. Security-fixed lockfile
  versions include `crossbeam-epoch 0.9.20`, `anyhow 1.0.103`, and
  `memmap2 0.9.11`.
- `LaunchOpts::foreground` now waits for the child and reports nonzero exits as
  errors. Its tests use a headless command instead of launching the host's
  graphical terminal.

### ass-ctl --json
- `ass-ctl` accepts a global `--json`/`-j` flag: the query commands
  (`windows`, `workspaces`, `outputs`, `notifications`, `journal`) then print
  machine-readable JSON (serialized straight from the IPC types) instead of
  human text, so scripts and the agent can parse the output. Control commands
  keep their text ack.
  ass-ctl gained a `serde`/`serde_json` dependency and enables aegis-core's
  serde feature. Loopback-tested.

### ass-ctl subscribe: stream server events
- `ass-ctl subscribe` connects, subscribes, and prints each server-pushed
  event as a line until the connection closes — making the IPC's event
  surface (WindowsChanged / WorkspaceChanged / Notified) consumable from the
  shell for scripts and the agent. A pure `format_event` helper formats each
  variant (unit-tested); the streaming loop is thin glue over the client.

### Dismiss notifications
- `NotificationQueue::dismiss(id)` removes a notification by id (returns
  whether it was present), mirroring a user "dismiss" before the TTL. The
  IPC `DismissNotification { id }` command (control), `ass-ctl dismiss <id>`,
  a main-loop drain, and toast click-to-dismiss wire it up. Unit-tested in
  `aegis-core::notify`.

### GetOutputs: query the live output list
- New `GetOutputs` IPC query and `ass-ctl outputs` expose the live outputs
  (connector + geometry), completing the introspection surface — windows,
  workspaces, notifications, and outputs are all queryable. A new
  `ass_core::output::OutputInfo` pairs the connector with its geometry; the
  server's `output_infos` builds it and the IPC handler mirrors it. Loopback-
  tested.

### Per-workspace tiling
- Tiling is now per-workspace (ADR-0024), not a single global flag. Each
  workspace remembers whether it is tiled, so one workspace can tile while
  another floats, and the state persists across switches. `Workspace` and the
  IPC snapshot carry a `tiled` flag; `set_tiling`/`ToggleTiling` flip the
  *current* workspace; `apply_tiling` tiles only when the current workspace
  is tiled. The server's global `tiling` bool is gone. Unit-tested in
  `aegis-core::workspace`.

### IPC: move a window to a workspace
- New `MoveToWorkspace { window, workspace }` IPC command (control) and
  `ass-ctl move-to <window> <workspace>` move a toplevel to a workspace at
  runtime — the script/agent analogue of the map-time window-rule
  assignment (ADR-0025). Backed by `Server::move_to_workspace`, which routes
  through the workspace model and drops focus if the window leaves the
  visible set.

### Chrome-aware tiling work-area
- Tiled windows no longer render under the dock. The `Chrome` trait gained a
  `reserved() -> Reserved` edge API (default none); the Dock reserves the
  bottom edge (`DOCK_HEIGHT + margin`). The Shell aggregates every
  component's reservation, and `apply_tiling` now tiles into the output's
  logical rect inset by those edges (`Reserved::inset`, unit-tested). The
  server gained `output_logical_rect` and `apply_tiling` again takes a
  work-area; the binary computes the chrome-aware rect each frame.

### ass-ctl: command-line driver for the IPC
- A new `ass-ctl` binary (and `ass_ctl` library) drives a running compositor
  over its IPC socket — the reference external tool (ADR-0027). Subcommands:
  `windows`, `workspaces`, `focus <id>`, `close <id>`,
  `switch <next|prev>`, `tiling`, `notify <summary> [body]`, `quit`, and
  `help` (which works without a server). Connects to
  `$XDG_RUNTIME_DIR/aegis.sock`; the library's `run` entry point is
  unit-tested against a loopback server.
- This makes the compositor scriptable from the shell and validates the
  client end of the IPC end to end.

### Notifications (M9, over the IPC)
- ass has notifications. The IPC `Notify { summary, body, app_id }` command
  (control) posts one; subscribers receive a `Notified { notification }`
  event, and `GetNotifications` queries the live queue. Notifications live
  in a time-expiring queue (default 5 s TTL) owned by the binary and shared
  with a new `Toast` chrome component, which renders them as a top-right
  stack (newest on top, capped at 5). No `Chrome` trait change — the toast
  reads the shared queue directly each frame.
- New pure module `ass_core::notify` (`Notification`, `NotificationQueue`
  with `push`/`expire`/`recent`/`snapshot`), unit-tested. The main loop
  pushes on `Notify` (broadcasting the event) and expires entries once per
  frame.
- This is ass's own notification path (ADR-0027 rejected D-Bus); a
  `org.freedesktop.Notifications` bridge is a possible later addition.

### Configurable tiling + output-geometry work-area
- The tiling gaps and master ratio are now configurable via a `[layout]`
  table (`gaps`, `master_ratio`), applied live on config reload. New
  `aegis-config` `LayoutConfig` section converts to `ass_core::layout::LayoutParams`.
- The tiling work-area now comes from the focused output's geometry
  (ADR-0028) rather than a hardcoded rect: the server tracks an
  `OutputGeometry` (`set_output_geometry`, called by the backend on resize)
  and `apply_tiling` tiles into its logical rect. With the nested backend
  (scale 1, no transform) the work-area is unchanged; real per-output scale
  and transform take effect when M7 wires backend geometry.
- `apply_tiling` no longer takes a work-area argument.

### Output geometry groundwork (ADR-0028)
- New pure module `ass_core::output` models one output's physical mode
  (`OutputMode`: width, height, refresh in millihertz), scale (`Scale`,
  fractional for HiDPI), transform, and global logical position
  (`OutputGeometry`). The logical size the chrome and clients see is derived:
  physical mode, axes swapped for 90°/270° transforms, divided by the
  (integer or fractional) scale. Unit-tested with exact assertions for
  identity, integer and fractional scale, axis-swap, their composition, and
  non-positive-scale fallback. This is the foundation for the multi-output
  milestone (M7) and the chrome-aware tiling work-area; server/backend wiring
  lands with M7. `Transform` gained serde derives so a geometry serializes.

### Window rules (ADR-0026)
- Config-driven placement rules, written as `[[window_rule]]` tables. A rule
  matches a newly-mapped toplevel by `app_id` and/or `title` (case-insensitive
  substring, AND-ed) and prescribes a workspace move and/or a forced layout
  role. The first match applies at first map.
  ```toml
  [[window_rule]]
  app_id = "firefox"
  workspace = 2
  role = "tiled"

  [[window_rule]]
  title = "calculator"
  role = "floating"
  ```
- A rule with no matchers matches nothing (a bare `{ role = "floating" }` does
  not catch every window). `workspace` is a 1-based index on the focused
  output and applies only if that workspace exists. `role` is `floating` or
  `tiled` (now lowercase on the wire).
- Tiling now respects the layout role: a `floating`-role window is exempt
  from tiling even when its workspace is in tiled mode (ADR-0024 floating
  exceptions). New pure module `ass_core::window_rule` owns the matching
  logic, unit-tested in isolation; `aegis-config` deserializes the rules and
  `aegis-compositor` applies them on map and on config reload.
- Limitation: rules evaluate at first map; `app_id`/`title` set after mapping
  are not re-evaluated yet (follow-up).

### Workspace replug-restore (ADR-0025)
- The workspace model now restores a disconnected output's workspaces when
  its connector returns. Each workspace remembers its birth connector
  (`Workspace.origin`); outputs carry a stable `connector` identity
  (`Output.connector`, surfaced in the IPC snapshot). Unplugging an output
  relocates its non-empty workspaces to the primary survivor (origin
  preserved); re-adding the same connector moves them home. `add_output`
  now takes a connector name. Fully unit-tested in isolation (the
  single-output server passes "nested" and never hotplugs, so its behavior
  is unchanged; real hotplug wiring lands with the multi-output backend,
  ADR-0028).

### Tiling (ADR-0024)
- New pure module `ass_core::layout` owns the tiling policy as geometry: a
  `Layout` trait (`layout(work_area, n_tiled, params) -> Vec<Rect>`), a
  `MasterStack` policy (master column + equal stack rows), `LayoutParams`
  (gaps, master ratio), and a `LayoutRole` (`Floating`/`Tiled`). A tiled
  window is still a `Window` with a position and size — the policy just sets
  them, never a separate container type. `Window` gains a `layout_role`
  field (`Floating` by default). Unit-tested in isolation with exact
  rectangle assertions.
- Server application: `Super+T` (keybind action `ToggleTiling`, configurable)
  or the IPC `ToggleTiling` command flips the current workspace to tiled.
  The master-stack policy runs over the workspace's windows each frame and
  reconfigures only those whose target rect moved, so steady state sends no
  `xdg_toplevel.configure` events (a new `reconfigure_with_size` forces an
  explicit width/height, unlike the advisory 0×0 state-bit path). The work
  area is the full output for now; chrome-aware margins are a follow-up.
- The IPC `ToggleTiling` command makes tiling scriptable (and drove the
  end-to-end design); the layout math is unit-tested.

### Workspaces (M6, first cut)
- ass is now workspace-aware. Each output owns a dynamic set of workspaces
  with one always empty at the end (the GNOME/niri model,
  [ADR-0025](docs/adr/0025-workspace-model.md)). A toplevel maps onto the
  focused output's current workspace; rendering, the chrome snapshot, and
  focus cycling see only the visible workspace's windows. Switching away
  from a window drops its keyboard focus (a `wl_keyboard.leave` is posted)
  so keystrokes do not route to a hidden window.
- New pure model `ass_core::workspace` (`WorkspaceModel`, `Workspace`,
  `Output`, `WorkspaceId`/`OutputId`) owns the semantics: toplevel
  place/remove/move, `switch`/`switch_to`, the trailing-empty invariant,
  empty-workspace reaping, multi-output independence, and output-removal
  relocation. It is unit-tested in isolation and has no flux, lens, or
  Wayland dependency.
- Key bindings gained two actions, `WorkspaceNext`/`WorkspacePrev`, bound by
  default to `Super+Right`/`Super+Left` and configurable (action names
  `workspace_next`/`workspace_prev`, aliases `ws_next`/`ws_prev`) through
  the config file's `[[keybind]]` section. A workspace switch with no live
  client is a no-op.
- The IPC exposes the workspace model (ADR-0027): `GetWorkspaces` returns a
  serializable snapshot of every output, its current workspace, and each
  workspace's toplevel ids; `SwitchWorkspace`/`SwitchWorkspaceTo` commands
  drive the same switch path as the key bindings; and a `WorkspaceChanged`
  event is pushed to subscribers whenever the model moves (switch, place,
  remove, reap). The binary grants all capabilities to local clients on the
  `$XDG_RUNTIME_DIR` socket (the boundary becomes load-bearing for the agent
  phase). The workspace snapshot types live in `aegis-core` (serde-derived) so
  the IPC sends them without reconstructing them.
- A top-center workspace indicator (`WorkspaceBar` chrome component) shows
  one numbered tile per workspace, highlights the current one (`[n]`), and
  switches on click. The `Chrome` trait's `render` now takes the workspace
  snapshot; the existing components ignore it. The bar hides while there is
  only a single workspace (nothing to switch to) and appears once a window
  maps.
- Out of scope for this cut (follow-ups): the optional tiling policy
  ([ADR-0024](docs/adr/0024-layout-model.md)) and workspace replug-restore
  ([ADR-0025](docs/adr/0025-workspace-model.md)) are not yet implemented.

### IPC and introspection surface (query, control, and events)
- ass now exposes a versioned IPC over a unix socket at
  `$XDG_RUNTIME_DIR/aegis.sock`, the foundation of the extension and
  automation surface ([ADR-0027](docs/adr/0027-ipc-and-introspection.md)).
  It is the path the chrome, external tools, and the later agent layer all
  share: every capability returns the same `ass_core::window::Window` the
  renderer and chrome read, with no separate wire DTO.
- The protocol is length-framed JSON with an explicit major version
  (`PROTOCOL_VERSION = 1`); a client offering any other version is refused at
  the handshake. The handshake negotiates capabilities (`query`/`control`/
  `session`); `query` is always granted, `control`/`session` are intersected
  against server policy.
- `query`: `GetWindows` returns the live toplevel snapshot in z-order.
- `control`/`session`: `Do` submits a command — `Focus`, `Close`, `Move`,
  `Cycle` (control) and `Quit` (session) — mirroring the operations the
  chrome and key bindings already perform. Commands are fire-and-forget:
  the server acknowledges queuing with `Ok`, not completion, and applies
  them on the main loop (the Wayland server state is not `Send`, so
  connection threads forward through a channel rather than touching it).
  Re-query or subscribe to observe the effect.
- Events: `Subscribe` opts a connection into server-pushed events; the
  compositor broadcasts `WindowsChanged` whenever the visible window set
  moves (focus, add/remove, retitle). Each connection runs a reader thread
  (protocol) and a writer thread (sole write-half owner), so responses and
  events never contend; the subscriber registry is reaped on disconnect.
- Bind failure is non-fatal (the compositor runs without IPC); a stale
  socket from a crashed run is removed on startup and on shutdown.
- New pure crate `aegis-ipc` (depends only on `aegis-core`, `serde`,
  `serde_json`) owns the schema, codec, server (`Handler` trait + accept
  thread + per-connection reader/writer threads), and reference client,
  verified end-to-end by loopback tests covering query, commands, capability
  refusal, and event delivery. `aegis-core` gained an optional, off-by-default
  `serde` feature deriving `Serialize`/`Deserialize` on the shared model
  types (`Window`, `WindowState`, `SizeHints`, `Point`, `Size`, `Rect`) so
  the IPC sends the same types rather than reconstructing them.

### Declarative configuration (TOML + live reload)
- Configuration now lives in a single TOML file at
  `$XDG_CONFIG_HOME/ass/config.toml` (defaulting to `~/.config/aegis/config.toml`),
  replacing the ad hoc `$ASS_KEYBINDS` environment variable as the source of
  truth for user-tunable behavior. The file carries an explicit
  `schema_version`; this build supports `1`. See
  [ADR-0026](docs/adr/0026-configuration-system.md) and the
  [configuration reference](docs/reference/config.md).
- The first section is key bindings, written as an array of `[[keybind]]`
  tables:
  ```toml
  schema_version = 1

  [[keybind]]
  mods = ["super"]
  key = "space"
  action = "launcher"

  [[keybind]]
  mods = ["super", "shift"]
  key = "q"
  action = "quit"
  ```
  Entries layer over the built-in defaults (a file with one binding keeps
  the rest). Modifier names: `shift`, `ctrl`/`control`, `alt`/`mod1`,
  `super`/`meta`/`win`/`mod4`. Action names: `launcher`, `close`, `cycle`
  (alias `next`), `prev`, `quit`. Key names cover letters, digits, and the
  common controls (`return`, `escape`, `tab`, `f1`–`f12`, arrows, …).
- The file is hot-reloaded: editing it on disk changes behavior without a
  restart, checked once per frame by mtime. A malformed file, an unknown
  `schema_version`, or an unresolvable `[[keybind]]` entry is reported as a
  structured `config:` diagnostic with field path and (for parse errors)
  source line, and never crashes the compositor. Good entries in a partially
  invalid file still take effect.
- New pure crate `aegis-config` (depends only on `aegis-core`, `serde`, `toml`,
  `dirs`) owns the schema, the loader, the watcher, and the migration logic;
  it is unit-tested in isolation. `ass_core::keybind::{mod_from_name,
  action_from_name}` are now public so the config layer reuses the existing
  name-resolution tables instead of duplicating them.
- `$ASS_KEYBINDS` remains honored as a **deprecated transitional override**
  (logged on each reload) and takes precedence over the file; it will be
  removed before the desktop phase closes. Move bindings into the
  `[[keybind]]` section of the config file.

### Real application icons in the dock
- The dock now renders decoded application icon textures instead of a fixed
  glyph when an icon is available for a window's `app_id`. The binary
  decodes each `.desktop` entry's raster icon once at startup into a flux
  texture, keyed by every `app_id` the entry might run as (`StartupWMClass`,
  the desktop-id stem, and the icon name, all lowercased), so the dock can
  look a running toplevel up by its `app_id`. Windows with no matching icon
  fall back to the glyph. SVG icons are not yet rasterized (no rasterizer
  dependency); entries whose only icon is SVG fall back to the glyph.
  Launcher-row icons remain a follow-up.
- This required a new raster-image capability in lens, which had none (its
  only icon API was a fixed glyph set). Added `lens_image` (draw a host-owned
  `flux_image` as a widget) and `lens_image_button` / `lens_image_button_active`
  (texture-backed variants of the icon buttons with identical hover / active /
  click behaviour) to lens, plus their Rust bindings. The pre-existing
  `LENS_DRAW_IMAGE` draw command (a reserved stub) is now implemented in the
  replay pass via `flux_canvas_draw_image`. `flux::Image` gained an `as_raw`
  accessor (all other flux types already had one).

### Build robustness
- `aegis-protocols` build script now probes `pkg-config --cflags-only-I
  wayland-server` for the include path instead of assuming `wayland-util.h`
  is in the compiler's default search path. Required on sysroot-based
  distributions (e.g. theseus/wright) where libwayland headers live in a
  build sysroot rather than `/usr/include`.
- `scripts/env.sh` now also configures the theseus/wright sysroot when
  present: `PKG_CONFIG_PATH` (so `wayland-server.pc` is found), `CPATH` (so
  the C compiler finds `wayland-util.h`, which its `.pc` advertises as
  `/usr/include` and pkg-config therefore drops from cflags), `PATH`
  (`wayland-scanner`), and `LD_LIBRARY_PATH` (`libwayland-server.so.0` at
  runtime). Harmless on conventional distros where wayland is in `/usr`.

### Soundness
- Fixed a use-after-free in `Server::drop`: surface boxes were reclaimed
  *before* `wl_display_destroy`, leaving each `wl_resource`'s `user_data`
  dangling for the destroy-notify fired during display teardown to
  dereference. The display is now destroyed first (its notifies free the boxes
  and null the slots); the reclaim loop then handles only orphaned slots.
  Manifested as a flaky shutdown segfault once any client had connected.

### Configurable key bindings
- Added global key bindings with a built-in default set and an optional
  `$ASS_KEYBINDS` override. The default set: `Super+Tab` cycles focus forward,
  `Super+Shift+Tab` backward, `Super+Return` toggles the launcher, `Super+Q`
  closes the focused window, and `Super+Shift+Return` quits. A bare Super tap
  still toggles the launcher alongside these.
- `$ASS_KEYBINDS` is a `;`-separated list of `mods+key=action` entries, e.g.
  `super+space=launcher;super+q=close;ctrl+alt+del=quit`. Recognised modifier
  names: `shift`, `ctrl`/`control`, `alt`/`mod1`, `super`/`meta`/`win`/`mod4`.
  Key names cover letters, digits, and common controls (`return`, `escape`,
  `tab`, `space`, `up`/`down`/`left`/`right`, `f1`–`f12`, …). Actions:
  `launcher`, `close`, `cycle`/`next`, `prev`, `quit`. User overrides take
  precedence over the defaults; the defaults remain as fallback. Malformed
  entries are logged and skipped.
- Matching is exact on the depressed modifier mask, so `Super+Q` does not also
  fire on `Ctrl+Super+Q`. A matched key is **consumed before client delivery**:
  the focused client never sees the key that triggered a global binding (a
  text editor does not insert `q` when you press `Super+Q` to close).
- New pure module `ass_core::keybind` (`Mods`, `Action`, `Keybind`, `Keymap`)
  with the parser and matcher, unit-tested in isolation (no flux/lens/Wayland
  dependency). `ass_core::input::KeyChar` gains a `mods` field carrying the
  xkbcommon depressed-modifier mask at press time.
- `Server::forward_input` now takes the keymap and returns the matched
  actions; `Server::keyboard_key` always advances xkbcommon state (so bindings
  and modifier tracking work on an empty desktop with no focused client) and
  suppresses posting for consumed keys. Added `Server::focused_toplevel_id`
  and `Server::cycle_focus(forward)` to back the `close` and `cycle` actions.

### Window minimization
- `xdg_toplevel.set_minimized` is now a real handler (was a no-op). The
  compositor hides the surface from rendering (`toplevel_frames` /
  `toplevel_dmabuf_frames` skip it) and from pointer hit-testing, but keeps
  it mapped so the client retains its buffers. If the minimized toplevel held
  keyboard focus it is dropped (`wl_keyboard.leave` posted, activated bit
  cleared) so typing no longer routes to an invisible window.
- Restore is focus-driven: any later focus gain on a minimized toplevel
  (`set_activated_for_surface` with `activated = true`, reached from the
  window list or dock click via `focus_surface_by_id`) clears the minimized
  flag, reconfigures, and brings the window back. No new chrome intent was
  needed — the existing `clicked` → `focus_surface_by_id` path restores.
- `ass_core::window::Window` gains a compositor-internal `minimized: bool`
  (not a `WindowState` bit, since `xdg-shell` defines no minimized configure
  state). The window-list panel marks minimized rows with `◌` and still
  lists them so the user can restore them; clicking a minimized row restores
  and focuses it.

### Build and dependencies
- Migrated the shell from the removed in-tree `flux-ui` binding to the split
  **flux / lens stack**. The old sibling `flux` monorepo was decomposed for
  v0.1 into focused libraries under `../optics`: `flux` (`libflux`),
  `lens` (`liblens`, the successor to `flux-ui`), and out-of-tree Rust
  bindings `flux-rs` (`flux` / `flux-sys`) and `lens-rs` (`lens` /
  `lens-sys`). The workspace now depends on `flux` / `flux-sys` from
  `flux-rs` and `lens` / `lens-sys` from `lens-rs`; every `flux_ui` reference
  in the shell became `lens`. The migration was a near-drop-in rename —
  lens's safe surface matches what `aegis-shell` used, and `lens-sys`'s
  bindgen allowlist covers the `flux_*` types the device-binding seam casts
  across. See [ADR-0023](docs/adr/0023-split-flux-lens-stack.md), which
  supersedes ADR-0005.
- The terminal binary's rpath relay now keys on `DEP_FLUX_RPATHS` and
  `DEP_LENS_RPATHS` (the `-sys` `links` metadata) so it resolves
  `libflux.so` and `liblens.so` from the meson build trees at runtime.
- Added `scripts/env.sh`: source it once per shell to export the dev-mode
  variables (`FLUX_BUILD_DIR`, `FLUX_SOURCE_DIR`, `LENS_BUILD_DIR`,
  `LENS_SOURCE_DIR`) the `-sys` build scripts use to locate freshly-built
  flux and lens without `meson install`. Set `ASS_DEV_ENV_USE_INSTALLED=1`
  to link installed libraries instead.
- `aegis-shell` now compiles end-to-end for the first time. A latent bug
  surfaced: the launcher's `emit` helper had been placed inside the
  `impl Chrome for Launcher` block (not a trait method). It is moved to the
  inherent `impl Launcher` block.
- Updated `README.md`, `docs/dev/guides/setup.md`, `docs/dev/project-layout.md`,
  and `docs/explanation/architecture.md` for the new dependency paths and
  the `flux-ui` → `lens` rename. Older ADRs retain their original `flux-ui`
  wording as historical record; ADR-0023 notes the equivalence.

### Launcher
- Added an application launcher: enumerate every launchable `.desktop` entry
  on the host (freedesktop.org Desktop Entry Specification) and expose it in
  the chrome as a top-center toggle that expands into a centered list. Click a
  row to launch, or search: type to filter, Up/Down to move the selection,
  Enter to launch, Backspace to delete, Escape to close. The launched process
  is detached — it runs in a new session via `setsid`, inherits the Wayland /
  XDG environment, and survives the compositor exiting.
- While the launcher is open it captures the keyboard: the `Chrome` trait
  gained `captures_keyboard` and `key_char` default no-ops (only the launcher
  overrides them), the main loop routes key events to the chrome and withholds
  them from the focused client, the server sends a proper
  `wl_keyboard.leave` on grab and `wl_keyboard.enter` on release
  (`Server::{grab,release}_keyboard_focus`, restoring the pre-grab focus only
  if nothing else took it during the session), and the server's
  `Keyboard::update_key` / `Server::key_char` resolve each key to an
  xkbcommon keysym + printable char to feed the search box. The
  query/filter/selection logic lives in a pure, unit-tested
  `aegis-core::launcher` module; the flux-ui component is a thin adapter.
- Added two new leaf crates: `aegis-desktop-entries` (desktop-entry parsing, `XDG_DATA_HOME`
  / `XDG_DATA_DIRS` traversal, deduplication with user-overrides-system
  precedence, locale resolution via `LC_MESSAGES`, `Exec` field-code
  expansion, and Icon Theme Spec lookup with the `hicolor` fallback) and
  `aegis-launcher` (the detached spawn path, terminal-emulator wrapping for
  `Terminal=true` entries).
- A bare **Super tap** (press and release with no other key in between) now
  opens the launcher from anywhere, even while an app has keyboard focus.
  Detection is a pure `ass_core::input::TapDetector` fed every key event;
  Super still works as a modifier in every other combo (the tap is observed,
  not intercepted). Left and right Meta are equivalent.
- The launcher is **aware of running apps**: activating an entry whose
  `StartupWMClass` (or desktop-id stem) matches a live toplevel's `app_id`
  focuses that instance instead of spawning a duplicate, via the existing
  focus-by-surface-id path. Running rows are marked with a leading `●`.
- Added `aegis-core::app::Entry` as the shared launchable-application model,
  `aegis-core::launcher` (with the `Launch::{Spawn,Focus}` outcome) for the
  search state machine, and
  `aegis-core::input::{KeyChar, KeyAction, key_action, TapDetector}` for the
  keyboard path — so the shell chrome needs no `aegis-desktop-entries` dependency.
- `aegis-shell` gains a `Launcher` chrome component, three `Chrome` trait
  methods (`captures_keyboard`, `key_char`, `toggle`), and a
  `ChromeEvents::spawn` intent; its dependency graph is unchanged. The binary
  wires enumeration to the launcher, drains the spawn intent into
  `aegis-launcher`, routes keyboard capture, and runs the Super-tap detector.
- See [ADR-0022](docs/adr/0022-application-launcher.md). Rendering real app
  icons as textures, a runtime application rescan, and a configurable
  keybind (e.g. `Super+Space`) are follow-up work. Apps that set neither a
  matching `app_id` nor `StartupWMClass` will not be recognized as running.

### Shell architecture
- Split `aegis-shell` into a pure core host and pluggable chrome components.
  `Shell` now owns only the flux-ui context, the per-frame window snapshot,
  the interaction sink, and a component registry; it has no built-in chrome.
  Each surface — the window-list side panel, server-side decorations, the
  dock — is a `Chrome` trait implementation in a `chrome/` module, registered
  by the binary via `Shell::add`.
- Added the `Chrome` trait and `ChromeEvents` sink as the seam: a component
  renders itself from the shared snapshot and input and pushes user intents
  (quit/focus/close/move) into the sink. The main loop's `set_windows`,
  `render`, and `take_*` calls are unchanged.
- See [ADR-0021](docs/adr/0021-chrome-component-trait.md). Adding a chrome
  surface (e.g. a future HUD bar) is now local: a new `Chrome` impl plus one
  `Shell::add` line.

### HiDPI
- `wl_surface.set_buffer_scale` is now applied at composite time on both
  the shm and dma-buf paths. A client that commits at scale N renders at
  1/N its buffer dimensions instead of N× the intended on-screen size.
- `SurfaceGeometry::buffer_scale` now defaults to 1 (the previous `i32`
  default of 0 would have divided by zero had any call site forgotten to
  populate it).
- `wp_viewport.set_source` rectangles are now also divided by
  `buffer_scale` when `viewport_dst` is unset, matching
  `weston_surface_update_size` and the `wp_viewport` spec.
- The renderer's incremental-upload path is bypassed when
  `buffer_scale > 1` (mirroring the existing `transform != Normal`
  bypass); full uploads on generation change remain correct.
- See [ADR-0020](docs/adr/0020-buffer-scale-applied-at-composite.md).

### Dock
- Added a macOS-style dock to the chrome: a rounded translucent panel
  anchored to the bottom-center of the output, holding one icon tile per
  mapped toplevel. Clicking a tile focuses that window; the activated
  window's tile is highlighted. Rendered as a `flux-ui` overlay, reusing
  the `clicked_window` → `Server::focus_surface_by_id` path with no new
  window-management API.
- See [ADR-0019](docs/adr/0019-dock-as-bottom-center-overlay.md).

### Wallpaper
- Added a new `aegis-wallpaper` crate that draws a user-chosen
  background as the bottom-most layer of every frame, beneath client
  surfaces and the chrome. Loaded via `$ASS_WALLPAPER` at startup; the
  clear colour shows through when unset or load fails.
- Still images decode through the `image` crate, covering PNG, JPEG,
  GIF, WebP, BMP, TIFF, TGA, QOI, ICO, and PNM.
- Animated GIF and animated WebP advance frame-by-frame on wall-clock
  pacing; sub-rect frames are composited onto the full canvas during
  decode so consumers see uniformly-sized buffers.
- Short videos decode through an external `ffmpeg` child process
  (`-pix_fmt bgra -f rawvideo -`) consumed by a background reader
  thread, which loops the source on EOF and exposes the latest frame
  to the main loop non-blocking. Requires `ffmpeg` on the host.
- See [ADR-0018](docs/adr/0018-wallpaper-crate.md).

### Foundation repair
- Fixed workspace dependency paths so `cargo build` resolves against the
  flux monorepo layout (`../flux/core`, `../flux/ui`) instead of the
  obsolete `../flux-ui` separate-repo layout.
- Initialized the repository as git; added `.gitignore`, `rust-toolchain.toml`
  (stable channel with `rustfmt` and `clippy`).
- Corrected build-path references in `README.md`, `docs/dev/guides/setup.md`,
  `docs/dev/project-layout.md`, `docs/index.md`, and
  `docs/explanation/architecture.md`.

### Soundness
- Added compile-time `assert_impl_opcode_count!` so every
  `*_interface_impl` struct carries exactly the request count the protocol
  advertises. The next vtable under/oversize becomes a hard build failure
  rather than latent undefined behavior.
- Fixed `wl_data_device_manager_interface_impl` (v3 binding, missing
  `destroy` opcode 2) — previously an out-of-bounds vtable read on any
  client `destroy` request.
- Removed the intentional `SurfaceRec` leak: surfaces own their slot index
  and back-pointer to `State`, the destroy notify detaches the entry and
  reclaims the box, and held dma-buf-backed buffers now receive
  `wl_buffer.release` on surface destroy.
- `seat.get_pointer` / `get_keyboard` / `get_touch` now allocate an inert
  resource for the requested new-id even when caps are zero, so a
  non-conforming client gets a no-op instead of a dangling id.
- `zwp_linux_buffer_params_v1.create_immed` failure now posts the
  protocol-required fatal `invalid_wl_buffer` error instead of silently
  leaving the client's new-id unallocated.
- The nested backend's `Drop` now explicitly destroys the `wl_compositor`
  proxy and the bound host `wl_pointer` if one was created.

### Architecture
- Adopted the `log` facade in every workspace crate, with `env_logger` as
  the single concrete implementation in the binary. `RUST_LOG` controls
  verbosity (default `info`).
- Migrated `ServerError`, `NestedError`, and `ShellError` to `thiserror`,
  removing handwritten `Display`/`Error` impls.
- Added `ass_core::input` with `InputEvent`, `ButtonState`, and the
  Wayland-state mapping helper.
- Extended `ass_core::SurfacePixels` / `SurfaceDmabuf` with
  `SurfaceGeometry` (position, window geometry, transform, buffer scale)
  and added an 8-case `Transform` enum mirroring `wl_surface` semantics.
- The `Backend` trait now requires `take_input(&mut self) -> Vec<InputEvent>`
  and `take_resize(&mut self) -> Option<Size>`; the nested backend
  implements both.

### Input pipeline (M1)
- The nested backend binds the host `wl_seat` (v4) and installs seat,
  pointer, and keyboard listeners. Host pointer and keyboard events
  translate to `InputEvent`s and buffer into `state.input_events`, drained
  by `Backend::take_input`.
- The server advertises pointer and keyboard capability (keyboard only
  when the xkbcommon keymap compiled successfully at startup), creates
  tracked `wl_pointer` / `wl_keyboard` resources, and exposes
  `Server::forward_input` to drive focus transitions and event dispatch.
- `Server::forward_input` hit-tests pointer motion against mapped
  toplevels, posts `wl_pointer.enter`/`leave`/`motion`/`button` to the
  focused client's pointer resources, and clears focus on host leave.
- The keyboard pipeline compiles a default `"evdev"/"pc104"/"us"` keymap
  via xkbcommon into a sealed memfd, sends `wl_keyboard.keymap` on each
  client bind, advances `xkb_state` on every key event, and posts
  `wl_keyboard.modifiers` and `wl_keyboard.key` to the focused client.
  Default repeat is 25 cps / 250 ms delay.
- Click-to-focus: pointer-button press transitions keyboard focus to the
  surface under the cursor; pointer motion no longer steals keyboard focus.
- The main loop mirrors drained input into `flux_ui::Input` before
  forwarding to the server; the shell's Quit button is now clickable.

### Compositor geometry
- `SurfaceRec.position` is assigned on first map (diagonal cascade,
  placeholder for M3 window-manager policy) and surfaced through
  `SurfaceGeometry` to the renderer.
- The renderer's `i*32` cascade offset is removed; draws use each
  surface's authoritative `position`. Hit-test and renderer now agree.

### Subsurface tree (M2)
- `SurfaceRec` gains `parent`, `children`, `subsurface_offset`, and
  `subsurface_above_parent` fields. `get_subsurface` links parent and
  child; `set_position`, `place_above`, `place_below` are implemented.
- Destroy detaches the subsurface from its parent (and any children from
  it) so no dangling pointers survive.
- The server emits four lists per frame (`subsurface_frames_below`,
  `subsurface_frames_above`, plus the dmabuf variants) with absolute
  positions. The main loop interleaves draws in z-order: below-subsurfaces,
  toplevels, above-subsurfaces.
- M2 surfaces only direct children of mapped toplevels; nested
  subsurface-of-subsurface chains are deferred. Sync-mode cascade is
  accepted but treated as desync.

### Format coverage
- The dma-buf protocol now advertises and the renderer accepts
  `DRM_FORMAT_ABGR8888` and `DRM_FORMAT_XBGR8888` (the byte-swapped pair
  of ARGB/XRGB), mapping them to flux's `RGBA8_UNORM`. The X-variants
  carry an undefined alpha that the server forces opaque on commit.

### Viewport crop and scale (M2)
- `wp_viewport.set_source` / `set_destination` are real handlers that
  store source rect (pixel coords) and destination size (logical pixels)
  on `SurfaceRec`, threaded through `SurfaceGeometry` to the renderer.
- Added `flux_canvas_draw_image_sub` (and Rust binding
  `flux::Canvas::draw_image_sub`) — a 5-line wrapper around an
  already-shader-ready path. No flux shader or pipeline changes.
- The renderer computes destination dimensions and source UV rect from
  the four combinations of source/dst set or unset and calls the right
  flux entry point.

### Buffer transforms (M2)
- `wl_surface.set_buffer_transform` is now a real handler that stores
  the transform on `SurfaceRec` (8 cases: Normal, Rotate90/180/270,
  FlipHorizontal, FlipRotate90/180/270).
- New `transform_pixels` helper in `aegis-render` applies each transform
  on the CPU at upload time, returning a borrowed `Cow` for `Normal`
  (zero cost) and an owned staging buffer for rotated/flipped cases.
  Six unit tests cover Normal-borrowed, Rotate90 (square and
  non-square), Rotate180, and FlipHorizontal.
- `wl_surface.set_buffer_scale` is also now a real handler, but its
  value is stored and not yet applied at composite (HiDPI clients
  render larger than intended until GPU-side transforms land in flux).

### Damage tracking (M2)
- `wl_surface.damage` and `wl_surface.damage_buffer` are real handlers
  that accumulate damage rects on `SurfaceRec`. The server rotates
  pending into committed at commit time and lends the slice via
  `SurfacePixels.damage`.
- The renderer's toplevel path now has three branches: cache miss /
  generation change → full upload; cache hit with damage and
  `Transform::Normal` → incremental upload via the new
  `flux::Image::update_region` binding (per rect, clamped to surface
  bounds); cache hit with no damage → skip.
- Damage is bypassed under non-Normal transforms (the math interacts
  with CPU staging non-obviously; the full-upload path still produces
  correct output). Documented in ADR-0015.
- `flux::Image::update_region` is a new Rust binding mirroring the
  existing C entry point.

### Chrome window list (M3)
- The shell renders a window-list panel below the existing Quit button.
  Each row shows the title (or `<untitled>`) with a focus marker for
  activated windows, and an `x` close button.
- `Shell::set_windows(Vec<Window>)` accepts a per-frame snapshot from
  the server; `take_clicked_window` and `take_closed_window` drain
  user interactions for the main loop to forward.
- New `Server::focus_surface_by_id(id)` drives keyboard focus from
  chrome (equivalent to click-to-focus but without synthesizing
  pointer events).

### Server-side decorations (M3)
- Per-window title bars drawn as `flux-ui` overlays anchored at each
  toplevel's absolute position. The bar shows the title and a close
  gadget; background colour differentiates activated windows.
- Click on the title area starts an interactive move via the existing
  `Server::start_interactive_move` API (no serial validation;
  compositor-initiated).
- Click on the close gadget posts `xdg_toplevel.close`.
- Title bar height and close-button width are visual constants
  (`TITLE_BAR_HEIGHT = 24.0`, `CLOSE_BUTTON_WIDTH = 24.0`); full
  `xdg_toplevel.set_window_geometry` frame-inset protocol integration
  is not implemented.

### Toplevel metadata and state (M3 partial)
- New `ass_core::window` module: `Window`, `WindowState`, `SizeHints`,
  `ResizeEdges`, and `Interactive` types with serialize-to-protocol-array
  helpers. Seven unit tests cover state-bit encoding, hints round-tripping,
  edge decoding, and interactive reporting.
- `SurfaceRec.window` is initialized when `xdg_surface.get_toplevel`
  fires and updated by real handlers for `set_title`, `set_app_id`,
  `set_parent`, `set_min_size`, `set_max_size`.
- `set_maximized` / `unset_maximized` / `set_fullscreen` /
  `unset_fullscreen` flip the corresponding state bit and emit a fresh
  `xdg_toplevel.configure` with the proper states array, followed by
  `xdg_surface.configure` for the ack serial.
- Activated state follows keyboard focus automatically via
  `change_keyboard_focus` → `set_activated_for_surface`.
- New `Server` API: `windows()` snapshots live toplevels for the shell,
  `close_toplevel(id)` posts `xdg_toplevel.close`, and
  `set_toplevel_activated(id, bool)` flips the activated bit and
  reconfigures.
- **Interactive `xdg_toplevel.move` / `resize`** with serial validation
  against the last button press. Motion during a grab updates the
  window's position (move) or size (resize, clamped to size hints with
  anchor preservation). Each resize posts a fresh
  `xdg_toplevel.configure` so the client reallocates. Button release
  ends the grab.
- Server-side decorations, overview launcher, `show_window_menu`, and
  `set_minimized` remain pending.

### Tests and CI
- Added unit tests for `ass_core` geometry (`Rect::contains`,
  `Transform::swap_axes`), `ass_core::input` (`ButtonState` Wayland
  mapping), `ass_render` (`Renderer::gc`), and `ass_server`
  (`Server::new` socket lifecycle).
- Added `.github/workflows/ci.yml` covering `cargo fmt --check`, clippy,
  and the flux-free test subset.

### Documentation
- Added ADR-0006 (FFI soundness discipline), ADR-0007 (logging facade and
  `Backend` input contract), ADR-0009 (input pipeline and pointer focus
  model), ADR-0010 (keyboard pipeline and xkbcommon ownership),
  ADR-0011 (subsurface tree and z-split rendering),
  ADR-0012 (toplevel metadata and state machine),
  ADR-0013 (interactive move and resize),
  ADR-0014 (buffer transform and viewport crop),
  ADR-0015 (per-commit damage tracking),
  ADR-0016 (shell/server window-management bridge), and
  ADR-0017 (server-side decorations via overlays).
- Updated `README.md`, `docs/dev/guides/setup.md`, `docs/explanation/architecture.md`
  to reflect the new build paths, `RUST_LOG`, `libxkbcommon` dependency,
  and the milestone status.
