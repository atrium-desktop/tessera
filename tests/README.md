# Root test suites

This package is the single external-test entry point for the workspace. It is a
workspace member but never a production dependency.

```text
tests/
  common/            shared helpers; re-exports tessera-test-support
  integration/       one entry, one link: main.rs + modules
  e2e/               one entry, one link: main.rs + modules
```

Start with the [core test plan](../docs/dev/standards/testing.md#test-plans).
It runs the root integration suite and builds the private Wayland scene
without a host desktop or installed Optics.

```bash
cargo run --locked -p xtask -- test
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
the real shell tray service. `tessera-test-support` supplies environment
guards, scratch directories, socket names, polling, and workspace/binary
lookup. Do not add normal dependencies from production crates to this package
or to `tessera-test-support`.

## Window update pacing

The reference workload is `tessera-window-pace`, a test-only Wayland client
built from this repository. A triple-buffered `wl_shm` window paints a 20-bit
serial in a small rectangle. It submits once per `wl_surface.frame` grant and
reuses a buffer only after `wl_buffer.release`. Each commit gets a separate
`wp_presentation.feedback`. The client keeps its samples in memory and writes
JSONL after the final feedback. On an early close or disconnect it writes the
partial stream with submitted and completed counts. The VT runner disconnects
the private compositor on timeout so the probe can report outstanding frames.
The reference client links to the Wayland client library and system runtime.

The CI regression runs over a socket pair against the real Tessera Wayland
server. It reads back the numbered pixels, withholds callbacks, and checks
the complete client capture. A child process records the production server's
events. The normal analyzer then joins each buffer generation, visible callback
and wire feedback in `--wayland-only` mode. CI also replays the physical
captures below through the same acceptance entry point used on VT2. Both
checks run without a desktop session or render device.

The same client supports `--scene Pattern|Cover WIDTH HEIGHT SOCKET` for
controlled overlap tests. Each instance connects to the controller's Unix
stream socket. Send `F` for one full update, `C` for a 64 × 16 marker,
`f` or `c` for continuous updates targeting 60 Hz, `i` for idle and `q`
to exit. The first commit always populates the entire buffer. Each command
except quit returns the cumulative commit count as a big-endian u64
after a Wayland round trip. This confirms submission, not presentation.
The existing pacing mode still uses actual presentation feedback.

The private test drives both clients one commit at a time. It inspects
the latest hidden pixels after the cover exits without a new background
commit. With native features the test also compares the compositor's
visible damage to an independent pixel mask. Use the
[live composition trials](../docs/dev/triage/video-gpu-handoff.md#live-shm-trial)
for continuous updates, nested rendering and optional physical output.

```bash
cargo nextest run --locked -p tessera-tests --no-default-features --features window-pacing --test e2e -E 'test(/^reference_window_pace::/)'
python3 -B -m unittest discover -s scripts -p test_window_pace.py
```

The rendering regressions also exercise texture handoff, per-slot pixel
preservation, panel clipping and Wayland buffer promotion. Run the affected
suites in the graphics-enabled build.

```bash
cargo nextest run --locked -p tessera -p tessera-platform -p tessera-composite -p tessera-shell \
  -p tessera-shell-client -p tessera-wallpaper -p tessera-wayland
```

For physical scanout, start on the original desktop with an idle logged-in
VT on the same seat. The standard entry point builds the binaries, uses
a bounded user service with independent seat restoration, and replays
the evidence. Append `--check` for preflight only.

```bash
cargo xtask test --suite physical-pacing --vt 2 --connector eDP-1 \
  --refresh-mhz 120000 --trace --wait-idle 90 --output target/flips-01 \
  --history target/performance.sqlite
```

For custom wallpaper or frame counts, build on the original VT. Use the fixed refresh rate
and connector name of the test output. The following example runs two
241-picture windows and one positive control at 120 Hz. VT2 needs a login for
the same user on seat0. Start the runner from the original desktop. It
activates the spare VT, starts an isolated DRM compositor, checks the
foreground during capture and returns the seat before analyzing the logs.

```bash
export TESSERA_DEV_PROFILE=release-fast
./scripts/run-drm-session.sh --build-only
cargo build --locked -p tessera-tests --no-default-features --features window-pacing --profile "$TESSERA_DEV_PROFILE" --bin tessera-window-pace
capture=$(mktemp -d)/vt2
python3 scripts/run-reference-window-pace.py \
  --capture-dir "$capture" --connector eDP-1 --refresh-mhz 120000 --control
```

Each independent client starts at picture 1. The first window may overlap
desktop startup. Later windows map on the same running desktop. All intervals
from the first through the last numbered picture count, including the first
transition. Time from the initial configure to the first flip is reported
separately, alongside client process launch to first flip and, for the first
window, desktop process launch to first flip. The strict check requires one kernel vblank between successive
pictures and a flip interval of at most 1.5 refresh periods. The positive
control sleeps 25 ms at the requested serial. Only one gap may occur, and
the measured hold must cover the missed display opportunities. The runner
also checks that each client actually completed the requested workload, that
the cold window shared an output frame with the shell, and that the configured
wallpaper was visible or installed during that window.
`--detail` adds CPU, GPU, shell, texture update, output slot preparation and wallpaper timing, and automatically enforces refresh-proportional pre-drop frame budgets (`gpu_p99_ms <= 50%`, `gpu_max_ms <= 75%`, `cpu_max_us <= 40%` of the refresh period, zero unexpected full-output repaints including the stall control, and zero spurious `chrome_dirty`/`outputs` causes).
`--wallpaper PATH` selects an image for a controlled startup comparison.
`--reload-wallpaper PATH` adds a window that keeps updating while the runner
atomically changes its private desktop configuration. The result requires the
named source to finish installing between two measured flips. For example,
append `--reload-wallpaper assets/wallpapers/parallax-alpine/far.png` to the
command above. To repeat a cold start, invoke the runner again with a new
capture directory. Increasing `--runs` opens more windows on the same desktop.
For the 4K live replacement use
`--wallpaper assets/wallpapers/parallax-alpine/far.png --reload-wallpaper assets/wallpapers/procedural-generation.png`.
The compositor in the published capture uses the local Optics 0.0.105 build.
[Linked worktree setup](../docs/dev/local-worktree.md)

A capture retains the client streams, compositor log, launch timestamps,
production IPC frame stats, kernel and boot identity, binary hashes and seat
restoration. New captures also fingerprint the mapped Optics and Vulkan
libraries. Fingerprinting runs after seat restoration to avoid warming
executable pages before startup. A new compositor process gives fresh GPU
resources. The OS page cache may already contain its code.

Replay the complete campaign from raw evidence. Exit 0 means the workload and
control met their expectations. Exit 1 reports a measured regression and
exit 2 reports missing or inconsistent evidence. The per-window analyzer
remains available for inspecting one numbered stream.

```bash
python3 -B scripts/run-reference-window-pace.py --replay "$capture"
python3 -B scripts/run-reference-window-pace.py --replay tests/fixtures/window-pace-campaign
python3 -B scripts/run-reference-window-pace.py --replay tests/fixtures/window-pace-submit-gap
```

The passing fixture (`tests/fixtures/window-pace-campaign`) includes a cold
launch, second window, live 4K wallpaper replacement, disjoint window+dock
damage telemetry (`repaint_rects` and `repaint_bbox_px`), shell stage spans,
injected 25 ms delay control, and a production `frame-stats` response. The
submission regression (`tests/fixtures/window-pace-submit-gap`) returns 1 at
picture 13. CI also removes or mutates individual records in these real
captures to exercise the `incomplete` (exit 2) verdict.

### Optics application integration

The optional toolkit regression targets application-side motion onset.

```bash
cargo run --locked -p xtask -- test --suite window-pacing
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

Run the two-second timing check on a quiet worker.

```bash
cargo run --locked -p xtask -- test --suite window-pacing --timing --output target/pace-01
```

The timing plan sets `LP_NUM_THREADS=0` for the 320×240 virtual output to
avoid an extra raster worker handoff. The deterministic-only plan keeps
one worker. Set the variable explicitly for controlled comparisons.
The probe records observer and client run-queue wait deltas from Linux
`schedstat` outside the timed loop. Missing counters remain unknown.
Cumulative waits can explain contention over the run but cannot assign
a particular missed slot to a thread. Both probes share
only the current session's Mesa shader cache. The observer waits on the
Wayland event-loop descriptor until the next absolute deadline and records
flush, dispatch and sample times. A late wakeup cannot trigger an extra
dispatch before reading the pixels. Use `--repeat 5` to archive five runs
with no retry-based pass. See [performance history](../docs/dev/standards/testing.md#local-performance-history).

This run starts a 120 Hz clock at the input that initiates motion. It samples
the window at 240 absolute deadlines, even when the client is late. The
first change must be visible at slot 1. Interval limits are P99 ≤ 1.5
periods, P99.9 ≤ 2.5 periods, and a maximum gap of 50 ms. The JSON includes
repeated pixels, whether their buffer changed, frame callbacks, sampling
lateness, missing observations and the Optics versions the client loaded.
A missed sampler slot fails the measurement. These timestamps describe the
virtual output on this worker. Physical scanout qualification uses the DRM
records described in the [pacing report](../docs/dev/triage/window-update-pacing.md).
Set `TESSERA_PACE_REQUIRE_EVERY_SLOT=1` on the timing command to require
all 240 numbered frames on time. A single repeated picture then fails the run.

Add `--trace` to record app decisions and presenter timings in
`optics.trace` alongside `pacing.json` and the suite's `report.json`.
The trace and the deadline report use `CLOCK_MONOTONIC`.

For a positive control, add `TESSERA_PACE_INJECT_DELAY=1` to the timing run.
The probe pauses for 12 ms while recording frame 120. On the reference run
slot 120 retained picture 119, and the Optics trace showed the delay in
`host_record_ns`. The ordinary interval budget passed and the every-slot
check failed. The JSON identifies runs with the injected delay.
