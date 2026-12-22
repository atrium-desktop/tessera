# Root test suites

This package is the single external-test entry point for the workspace. It is a
workspace member but never a production dependency.

```text
tests/
  common/            shared helpers; re-exports tessera-test-support
  integration/       one entry, one link: main.rs + modules
  e2e/               one entry, one link: main.rs + modules
```

Start with the [test plans](../docs/dev/standards/testing.md#test-plans).
Native-free integration and private Wayland tests run directly with
`cargo nextest run` without a host desktop or installed Optics.

```bash
cargo nextest run --locked -p tessera-tests --no-default-features --test integration
cargo nextest run --locked -p tessera-tests --no-default-features --features window-pacing --test e2e -E 'test(reference_window_pace::)'
```

Run both root suites with native features:

```bash
cargo nextest run -p tessera-tests
```

The end-to-end modules spawn the production binaries as separate processes.
`.config/nextest.toml` builds the MCP bridge separately from native siblings
before tests that need them, because a test that runs `cargo build` itself blocks on the
target-directory lock the runner already holds. Running the suite outside
nextest means building those binaries first.

Run the native-free subset (native modules are compiled out):

```bash
cargo nextest run -p tessera-tests --no-default-features
```

The `native` feature gates tests that need the compositor binary, gfx/optics-ui, or
the real shell tray service. The optional `miracast` feature
([ADR-0338](../docs/adr/0338-optional-miracast-module.md)) gates the Miracast
integration and fake-NetworkManager E2E suites (excluded from default runs).
`tessera-test-support` supplies environment
guards, scratch directories, socket names, polling, and workspace/binary
lookup. Do not add normal dependencies from production crates to this package
or to `tessera-test-support`.

## Desktop automation

`tests/common/driver.rs` (`DesktopDriver`) drives a real, isolated `tessera`
compositor process over its production Wayland socket, scoped owner-admin IPC,
and event-driven `Request::Subscribe` push stream.
`tests/e2e/desktop_automation.rs` exercises full-stack window mapping, synthetic
pointer/keyboard interaction, pixel-verified GPU output captures (including
Vista visual transitions), WM/workspace lifecycle, HiDPI headless geometry,
dynamic multi-output virtual hotplug/resize/input routing (`VIRTUAL-ext-1`),
first-party `tessera-settings` single-instance route hand-off
(`appearance` → `display`) with pixel-verified UI updates, and real `tessera`
CLI queries — using zero external desktop applications.

```bash
# Headless offscreen CI/local mode (default)
cargo nextest run --locked -p tessera-tests --test e2e -E 'test(desktop_automation::)'

# Visual nested playback on a local desktop
TESSERA_AUTOMATION_BACKEND=nested TESSERA_AUTOMATION_PACE_MS=300 \
  cargo nextest run --locked -p tessera-tests --test e2e \
  -E 'test(desktop_automation::full_desktop_automation_lifecycle_and_real_interaction)'
```

### Settings touchpad gestures

Run `cargo nextest run --locked -p tessera-tests --test e2e -E 'test(settings_gestures::)'`
with Mesa lavapipe installed. The test uses a private Wayland connection and
temporary XDG directories. It samples the real Settings buffers and checks
the saved camera in a second process. The test uses a static copy of the
bundled VRM so idle animation cannot pass a gesture assertion.

Input starts at Tessera's Wayland server. The pinch and finger-scroll samples
come from libinput 1.31.0 in an isolated Linux 6.12 guest with a virtual
type-B touchpad. The regression replays those samples without access to host
input devices. Physical sensor behavior, driver configuration and hardware
latency require separate device testing.

### Show Desktop hot corner

Run the isolated nested test with
`cargo nextest run --locked -p tessera-tests --test e2e -E 'test(nested_show_desktop)'`.
It starts a headless Tessera parent and a nested Tessera desktop. The parent
clicks inside the nested window so the child receives Wayland pointer events
through its normal hot-corner handler. Direct IPC input to the child would be
rejected over compositor chrome.

Each click and the following pointer move arrive in one input batch. The test
reverses the reveal twice and checks focus after each click. It compares both
upper slide paths on the nested desktop and the entire virtual extension
against empty desktop captures. Three Wayland clients keep their geometry and
minimize state. The focused client's input counters verify that a click while
hidden stays on the desktop and a key after restoration reaches the client.

Physical input, direct scanout and hardware planes require
[VT/DRM verification](../docs/dev/verification/vt-drm-verification.md).

## Window update pacing

The reference workload is `tessera-window-pace`, a test-only Wayland client
built from this repository. A triple-buffered `wl_shm` window paints a 20-bit
serial in a small rectangle. It submits once per `wl_surface.frame` grant and
reuses a buffer only after `wl_buffer.release`. Each commit gets a separate
`wp_presentation.feedback`. The client keeps its samples in memory and writes
JSONL after the final feedback. On an early close or disconnect it writes the
partial stream with submitted and completed counts so abrupt compositor
disconnects still report outstanding frames.
The reference client links to the Wayland client library and system runtime.

The CI regression runs over a socket pair against the real Tessera Wayland
server. It reads back the numbered pixels, withholds callbacks, and verifies
the client JSONL capture directly against the production server's
`tessera::app_frame` JSON trace inside the Rust e2e test, without a desktop
session or render device.

For vista workloads, follow the [single profile procedure](../docs/dev/verification/overview-pacing.md).
It covers static and whole-window streaming loads on headless, nested and
native DRM outputs. The profile uses `--scene Pattern|Cover WIDTH HEIGHT SOCKET`.
The Unix stream commands are `F` for a complete frame, `f` to stream complete
frames at a target of 60 Hz, `?` to read the counter without changing the
deadline or committing a frame, `i` to idle and `q` to exit. Only the private
overlap regression sends `P` after mapping to change a centered 32 × 32
patch once. This checks pixel preservation and damage coordinates. Each
non-quit command returns the cumulative commit count as a big-endian u64
after a Wayland round trip. Use the separate callback-paced mode for
presentation feedback.

The private test checks single commits and timed streaming. It inspects
the latest hidden pixels after the cover exits without a new background
commit. With native features the test also compares the compositor's
visible damage to an independent pixel mask.

```bash
cargo nextest run --locked -p tessera-tests --no-default-features --features window-pacing --test e2e -E 'test(/^reference_window_pace::/)'
```

The rendering regressions also exercise texture handoff, per-slot pixel
preservation, panel clipping and Wayland buffer promotion. Run the affected
suites in the graphics-enabled build.

```bash
cargo nextest run --locked -p tessera -p tessera-platform -p tessera-composite -p tessera-shell \
  -p tessera-shell-client -p tessera-wallpaper -p tessera-wayland
```

### Optics application integration

The optional toolkit regression targets application-side motion onset.

```bash
cargo nextest run --locked -p tessera-tests --no-default-features --features optics-window-pacing --test e2e -E 'test(/^window_pace::/)'
```

The native regression builds a small Optics app with Meson, a C23-capable
compiler and the `optics-app` pkg-config package. It uses the installed
Optics libraries or the Meson build selected by `OPTICS_BUILD_DIR` in a
linked development checkout. Mesa lavapipe draws the pixels. The client
connects directly to a private Tessera Wayland server over a socket pair.
This runs in the full-workspace CI suite and requires no desktop session.

The app starts with eight callbacks on a static picture. It receives a burst
of 16 real Wayland pointer moves over unchanged content and the server checks
that the buffer generation stays fixed. Key A starts a
240-frame animation. The test reads the eight-bit frame number and the
buffer generation on every grant. Key B repeats picture 3 in the fourth new
buffer and the test must identify that exact repetition. Key C starts motion
while the server holds an idle callback. A task on the app event loop reports
its first paint decision, and the test requires the first numbered buffer to
reach the server before it releases that callback. This assertion also runs
in the default suite on a busy CI worker.

The ignored timing probe (`window_pace::live_optics_motion_onset_at_fixed_refresh_deadlines`)
can also be run directly on a quiet worker with `cargo nextest run` and
`--run-ignored only`. Set `TESSERA_PACE_REQUIRE_EVERY_SLOT=1` to require all
240 numbered frames on time, or `TESSERA_PACE_INJECT_DELAY=1` for a 12 ms
positive control on frame 120. Physical scanout findings are documented in the
[pacing report](../docs/dev/triage/window-update-pacing.md).
