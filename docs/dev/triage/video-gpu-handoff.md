# Video GPU performance handoff

An opaque foreground window can reduce visible video damage to a few strips.
The pixels under it must still be ready when it moves, fades or disappears.
Preserve the output color pipeline, refresh cadence, overlay ordering and
upload and preview behavior in [ADR-0310](../../adr/0310-visible-damage-and-overlay-color.md).

**Decision.** Keep visibility policy in Tessera and image repair in Optics.
The controlled covered case shrank to 16% of the target and stayed there
through repair. The three-image replay found no unexplained expansion.
On the physical panel, the same clip has a different aspect ratio from
the screen. The visible video updates cover 4.59% of the panel. Keep
the physical and nested measurements separate.

## What to measure

Keep these quantities separate.

| Quantity | Owner and interpretation |
| --- | --- |
| Submitted and visible logical area | Wayland supplies opacity and geometry. The runtime supplies the mixed SHM and DMA-BUF stack. [Desktop occlusion](../../../crates/tessera-composite/src/presentation/damage/occlusion.rs) subtracts proven interiors only from stable content changes. Structural changes damage both footprints. |
| Physical damage | [Runtime](../../../crates/tessera/src/runtime/damage.rs) combines visible changes with shell, cursor, transition and output state. [Output rendering](../../../crates/tessera/src/runtime/output_target_render.rs) submits the current physical delta. |
| Repaint | Optics owns per-image history. Its `libs/gfx/src/core/frame.c` computes the union of missed and current deltas for offscreen images. A window with persistent content can repair the swapchain separately by copy. Commit only the current delta. |
| GPU work | Optics Vulkan clears, scissors and encodes per area. A large bounding box can enclose untouched pixels. [GPU timestamps](../observability.md#gpu-frame-samples) measure stages, which can overlap. |
| Presentation | Tessera checks color and plane eligibility. DRM validates the entire atomic set. Direct scanout and plane-only flips contribute no acquired target pixels. Never put an overlay above an occluder to save work. |
| Engine activity | The external observer samples the compositor PID and an explicit player tree. Keep Render, Video, copy and other engines separate. A stopped decoder says nothing about foreground updates. |

## Prepare a pair

The historical releases were Tessera v0.0.114 (`80c7edc7`) and v0.0.115
(`6ca582ad`, visibility change in `7d53d58e`). Both pin Optics v0.0.106
(`96de8231caafdabf98c2354a0243f7db5e79fb1b`). Other changes shipped between
these releases. Use the same build profile, library, GPU, power policy and
clip for both. A release comparison alone cannot isolate a single change.

Follow [Local Worktree](../local-worktree.md). The ignored Cargo override
redirects both Rust bindings and shared objects. The sibling Optics checkout
is shared across Tessera worktrees. If switching Optics trees, change every
patch path and both directory variables together. Keep the local lockfile
unstaged and verify tagged dependencies separately on the canonical checkout.

```bash
git status -sb
git rev-parse HEAD
git -C ../optics status -sb
git -C ../optics rev-parse HEAD
git config --get core.hooksPath
cmp .cargo/optics-local.toml .cargo/config.toml
meson compile -C ../optics/build
./scripts/run-drm-session.sh --build-only --profile release-fast
cargo tree -i optics-gfx
target/release-fast/tessera --version
readelf -d target/release-fast/tessera | grep -E 'RPATH|RUNPATH'
ldd target/release-fast/tessera | grep liboptics
```

Check for `.githooks`, Rust crates under `../optics/crates` and local shared
objects under `../optics/build/libs`. A static install can have no mapped
Optics libraries. Restart the test compositor after a library rebuild.
Keep the desktop running. Stop all builds before timing.

## Choose the smallest test

| Question | Entry point | Required environment |
| --- | --- | --- |
| Do the pixels, surface order and damage survive an overlap and reveal? | Private socket test below | Build dependencies for the Wayland client and server. No display, media, hardware GPU, VT or systemd. |
| Does the real tracker subtract precisely the covered interior? | Same test with the default features | Also needs the native build dependencies for Optics. |
| How much does a compositor redraw under a controlled load? | Nested SHM trial | A Wayland host, Vulkan, D-Bus utilities and Python 3.11+. |
| How does the same scene behave on an actual output? | DRM SHM trial | An available seat, display, GPU and VT. Remote VT control requires systemd and logind. |
| What changes with browser decode, DMA-BUF and direct scanout? | Chrome comparison below | Additional external applications, media, driver capabilities and counters. |

### Private Wayland regression

Use the [test plans](../standards/testing.md#test-plans). Commands below
assume a configured `cargo xtask` alias. From a clean checkout use
`cargo run --locked -p xtask -- test` with the same options.
Cargo builds both sides of the test.

```bash
cargo xtask test
cargo xtask test --suite composition
cargo xtask test --suite performance
```

The [test](../../../tests/e2e/reference_window_pace.rs) controls two copies
of the [fixture](../../../tests/fixtures/scene.rs) over private sockets.
The server inspects committed pixels and damage after each acknowledged
step. The native test also checks every pixel of the damage mask. Neither
uses frame-rate thresholds. See the [test suite](../../../tests/README.md)
for the available modes.

### Live SHM trial

The runner builds the compositor and the two clients before taking a
display. Both sides of a comparison use the same client executable.
The workload needs no desktop application, fonts, codec or clip.

```bash
trial=$(mktemp -d "$HOME/tessera-scene-XXXXXXXX")
cargo xtask test --backend nested --trace --output "$trial/scene"
cargo xtask test --vt 2 --check
```

After reserving the spare VT as described below, use
`cargo xtask test --vt 2 --output "$trial/drm"`. Add `--config` to
specify a connector and mode. For an interactive getty without remote
activation use `cargo xtask test --backend drm` on that active VT.

The default scene runs fullscreen updates, covered updates, a quiet period,
a 64 × 16 marker, full foreground fills and exposed updates. Both surfaces
are opaque XRGB shared-memory buffers. The controller waits for acknowledgements
and records the number of client commits including settling time. Server
publication deltas cover the sampling interval only. The marker and fill
exercise two damage shapes without simulating actual terminal layout.

Active phases must publish frames. The observer rejects a counter reset,
a compositor change or a non-increasing sample clock. Idle phases can have
zero published frames. A missing area estimate stays absent. Each capture
records the supplied configuration digest and the loaded Optics library
digests. Paired trials require matching configurations across builds and
stable binaries and libraries within each build. Use the same runner version
for all six trials.

For a physical SHM comparison omit both `--suite compatibility` and `--clip`.
Missing DRM counters leave engine rates absent. Frame and area observations
remain available. SHM upload costs differ from imported buffers. Never
combine SHM and browser results in a single comparison.

## Repeatable Chrome comparison

The [trial runner](../../../scripts/run-video-gpu.py) needs Python 3.11+,
Flatpak Google Chrome, Foot, a Wayland session or a spare logged-in VT,
and permission to read the test processes' DRM fdinfo for engine rates.
`cargo xtask test --suite compatibility` generates a ten-second local H.264
clip with FFmpeg and runs a nested trial. For separate comparisons, prepare
one clip and reuse its exact bytes across runs.

```bash
trial=$(mktemp -d "$HOME/tessera-video-XXXXXXXX")
ffmpeg -f lavfi -i 'testsrc2=size=1920x1080:rate=60' -t 10 -threads 4 \
  -c:v libx264 -preset veryfast -crf 22 -pix_fmt yuv420p \
  -movflags +faststart "$trial/video.mp4"
cargo xtask test --suite compatibility --clip "$trial/video.mp4" \
  --output "$trial/nested-1"
```

For physical KMS, use the [spare VT procedure](../verification/vt-drm-verification.md#keep-a-running-desktop-on-its-own-vt).
Log in through getty on the spare VT as the same user, leave the shell idle
and return to the desktop. Save a configuration for your actual connector
in `$trial/config.toml`. Verify the resulting mode and scale in each capture.
The original eDP-1 panel used these settings.

```toml
schema_version = 2
[[output]]
connector = "eDP-1"
mode = "3072x1920@120"
scale = 2.0
```

On systemd with logind and the libseat logind backend, run the
[VT controller](../../../scripts/run-video-gpu-vt.py) from the desktop
or tmux. This takes over the physical display until the trial ends.
Use a spare VT reserved for the test. The idle hint alone cannot prove
the shell has no work in progress. Replace 2 with the chosen VT number.

```bash
loginctl list-sessions
cargo xtask test --suite compatibility --vt 2 --trace \
  --config "$trial/config.toml" --clip "$trial/video.mp4" --output "$trial/trace"
cargo xtask test --suite compatibility --vt 2 --compare /path/to/older/build-root \
  --config "$trial/config.toml" --clip "$trial/video.mp4" --output "$trial/pairs"
```

The entry point builds A from this checkout. Build B with its complete
`target/release-fast` siblings before passing its root to `--compare`.
The controller uses one logind-aware launcher for both. It pins the login
IDs, checks local ownership and active seat, then requests activation.
It never sends input to the login shell. The desktop remains running.
Use `systemctl --user stop tessera-video-vt.service` to stop early.
The stop hook restores the original session if the test VT is still active.
Keep the original VT shortcut available in case the service manager fails.

The comparison runs A/B, B/A, A/B and writes `comparison.json` after
rechecking the clip, browser, display, binaries, window geometry and raw
engine intervals. Check path and frame counts before interpreting medians.
Each DRM trial waits seven seconds after requesting fullscreen to allow
transient UI to disappear. Never infer direct scanout from fullscreen state.

For manual startup from the active spare VT, set `trial` in that shell and run

```bash
timeout -k 10s 95s python3 -B scripts/run-video-gpu.py --backend drm \
  --config "$trial/config.toml" --clip "$trial/video.mp4" "$trial/drm-1"
```

The runner launches a prebuilt development session with private IPC, Wayland
runtime, configuration and compositor D-Bus. It uses a disposable offline
Chrome profile and a local file. It requires one upright output. Supply
`--root /path/to/other/worktree` to run its matching launcher and binaries.
Keep one new result directory per run. Alternate order for at least three
trials per version. Record commits, compiler, kernel, driver and power state
alongside the captured binary and clip hashes, Chrome build and library paths.

Each trial samples fullscreen playback, playback behind Foot, covered pause
with an idle terminal, a numeric counter, scrolling text, and resumed playback
after minimizing Foot. The exposed window stays in floating geometry. Inspect
the actual geometry, foreground state and presentation paths for each phase.
Foot rounds sizes to its character grid. The simple timer-driven controls
target 60 updates/s. Use observed counts. Reject a phase with the wrong state,
inaccessible counters, insufficient active frames or interference from another
GPU workload. Keep the observer off the display.

### Observe another player

Use the matching CLI and IPC socket. Pass the host PID of the isolated player,
including another `--player` for a separately launched GPU helper if needed.

```bash
python3 -B scripts/video_gpu.py --tessera target/release-fast/tessera \
  --player "$player_pid" --seconds 20 "$trial/covered.jsonl"
```

[The observer](../../../scripts/video_gpu.py) samples every 500 ms. It groups
PCI DRM counters by device and client ID across descendants, then divides
engine nanosecond deltas by elapsed monotonic time. Engine class totals can
exceed 100% on parallel hardware. Missing or reset counters and client turnover
invalidate an interval. Review `invalid_intervals` and raw per-client values.
Empty counters are unavailable. The generic CLI alone reports only compositor
Render utilization among process-specific counters.

Frame counts, budget misses and paths are cumulative deltas. IPC normally
refreshes every 16 submissions and on stalls. A flat total can hide a short
tail. The observer requires 272 new frames before reporting area estimates
from the final 256-frame window, allowing one publication interval at entry.
It omits them when there were no acquired targets. Never average overlapping
rolling windows or interpret a retained window after pause as current activity.

## Locate the first expansion

1. Repeat a separate run with `--trace`. The runner writes `frames.jsonl`
   for completed `recorded` stages. Match `record_start_mono_us` × 1000 to
   the phase's `mono_ns` range. A final query can remain uncollected if
   playback stops. The raw log contains the individual stages.
   Join `damage.visibility` to
   `tessera::cpu_frame` and `tessera::gpu_frame` by `assessment`. One
   assessment can produce zero or multiple targets. Join late timestamp
   records and flips by process and original `frame`. Use `image_index`
   within a target lifetime for image reuse. `slot` identifies the query
   resources. Never group separate stages as extra frames.
2. Compare stable surface `submitted_area` and `visible_area` in logical
   pixels. Account for other damage, scale, rotation and startup before
   comparing physical `damage_px` and `repaint_px`. Compare rectangle
   count and `repaint_bbox_px` alongside the area. Window sums are capped
   estimates. Inspect [KMS eligibility](../../how-to/kms-overlay-validation.md)
   independently of composition.
3. Check Optics first use, full invalidation, history expiry and the 64-region
   limit. Compare exact pixel sets in its three-image replay. For equal areas
   compare four near and four far patches, then four and sixteen at identical
   bounds. The clear-only control retains output encoding. It cannot isolate
   shader time by itself. Keep recording CPU, GPU timestamps, batch wall
   times and engine percentages in separate columns.
4. Preserve full-redraw pixel equivalence on move, fade, fragmented opacity,
   reveal without a new commit and all eight transforms. Only change a layer
   when a repeatable excess remains after these controls.

```bash
cargo nextest run -p tessera-composite -E 'test(occlusion) | test(overlay_matches_direct) | test(bypass_requires_opaque_rgb)'
cargo nextest run -p tessera-composite --run-ignored only --no-capture -E 'test(measure_covered_video_composition)'
meson test -C ../optics/build --print-errorlogs damage_history frame_damage partial_paint offscreen present_damage
../optics/build/tests/gfx/bench/bench_damage
../optics/build/tests/gfx/bench/bench_damage --reverse
```

The benchmark and expanded replay require the companion Optics test changes.
Use the full Meson suite and `./tools/format.sh --check` in Optics after edits.

## Evidence and remaining limits

The original raw captures and Chrome clip are unavailable. Treat these
pre-fix i915 session summaries as historical leads only.

| Phase | Duration | Tessera Render | Chrome Video | Path |
| --- | ---: | ---: | ---: | --- |
| Fullscreen | 28 s | 0% | 4.91% | 3,024 direct frames |
| Covered by Foot | 22 s | 47.38% | 5.26% | 1,280 composited frames |
| Foot focused | 36 s | 35.54% | 0% | 2,358 composited frames |
| Fullscreen paused | 45 s | 0% | 0% | Quiet |

The cover was at logical (29, 26) with size 1467 × 897. Primary was fixed
at z=0 below every overlay. Recheck other hardware. An uncontrolled later
snapshot had 11.1% damage and 23.6% repaint. The ratio alone cannot identify
a history defect.

The initial nested mpv comparison used different build profiles. A later
matched `release-fast` replay on 2026-12-12 used a private 1280 × 720 River
host and [the synthetic clip](../observability.md#repeatable-covered-video-comparison).
The 1180 × 644 terminal left 165,324 of 921,600 pixels after the edge guard.
Three alternating pairs gave median covered Render of 12.84% and 3.34%,
exposed Render of 3.96% and 6.90%, and zero additional published frames on
pause. The exposed cost varied considerably. No active phase missed its
execution budget. A separate cached offscreen replay at 3072 × 1920 measured
2.342 versus 0.461 ms/frame for 5,898,240 versus 653,540 pixels. This includes
queue drain and excludes decode, recurring uploads, readback and KMS. A
later full/partial/partial/full check measured 7.613/1.224/1.228/6.059 ms.
The area reduction was reproducible. Absolute times were load-sensitive.

### Isolated Chrome control on 2026-12-12

The same Intel i915 machine (Mesa 26.1.3) ran three pairs under the private
1280 × 720 host. Both releases used the same Optics build. The newer
release included the diagnostic changes with tracing disabled. Chrome
159.0.8154.58 played the offline H.264 fixture at 1920 × 1080, 60 fps
(SHA-256 `31c0e22ca683b37a8daf7995ec511bf78f546258dbb9cc6aa3c12cfad42acb47`).
Foot rounded to 1206 × 645. Three original runs reverted to a 1050 × 700
player on leaving fullscreen. They were discarded and repeated with the
same binaries and clip. The accepted order was new/old, new/old, old/new.
The runner now waits for the transition, reapplies geometry and verifies
window snapshots at both ends of every phase. Each cell below is a median
across three trials.
All paths were composited, with no reported execution budget misses.
The older version did not publish the target area counters.

| Phase | Older Render | Newer Render | Newer Chrome Video | Newer repaint |
| --- | ---: | ---: | ---: | ---: |
| Fullscreen | 3.82% | 6.87% | 19.73% | 100.00% |
| Covered | 7.15% | 3.64% | 15.01% | 16.00% |
| Covered pause, idle | 0.00% | 0.00% | 0.00% | No published delta |
| Covered pause, counter | 0.77% | 1.17% | 0.00% | 0.09% |
| Covered pause, scroll | 6.23% | 10.75% | 0.00% | 84.40% |
| Exposed | 2.65% | 3.58% | 16.65% | 100.00% |

The newer covered Render samples ranged from 1.71% to 16.50% with the same
build and area. GPU frequency varied from 800 to 2350 MHz and the host
desktop remained active. Treat these engine percentages as descriptive.
In a separate trace, all 335 recorded covered frames had a 921,600 to
147,428 logical pixel visibility change. Median physical damage and repair
were both 147,428 across four strips with a full-screen bounding box.
The slot and image index differed on 266 of these frames. The counter and
scroll controls had median repair of 810 and 777,870 pixels respectively.
A second trace reproduced the exact covered area on 351 of 351 frames.
It also captured one idle-phase frame despite a flat published count.
Scrolling can cause substantial compositor work with zero Video activity.
The source of the historical 35.54% remains
unknown.

### Equal-area Optics replay

Six runs alternated forward and reverse order at 1920 × 1080. Each row
covers 262,144 pixels. Values are medians of six means, each from 80 samples
after 12 warm-up frames. Recording excludes frame acquisition and submission.
The last two columns use one logical cached image draw.

| Layout | Clear and encode GPU, ms | Recording, µs | Canvas GPU, ms |
| --- | ---: | ---: | ---: |
| One patch | 0.188 | 12.5 | 0.265 |
| Four nearby | 0.137 | 13.7 | 0.326 |
| Four far apart | 0.147 | 14.1 | 0.308 |
| Sixteen at the same outer bounds | 0.241 | 36.9 | 0.429 |

In a separate diagnostic build, an execution barrier preceded timestamps
around the final `record_output_blits` call. The cached-image cases in table
order measured 0.148, 0.209, 0.222 and 0.212 ms. Serialization changes
pipeline overlap. Do not subtract these values from the canvas measurements.
There were no memory traffic counters in this experiment. The sixteen-patch
case cost more to record, but the four-strip video case provides no evidence
for merging across untouched pixels or changing the output transform.

### Physical KMS on 2026-12-13

A separate logged-in VT on the same Intel i915 machine drove eDP-1
at 3072 × 1920, 120 Hz and scale 2 on battery. Both development builds
used the same dynamic Optics libraries, browser build and H.264 fixture
as the nested comparison. The newer build included the final observer
changes. Both builds used medium Vulkan queue priority.
Foot landed at logical (29, 26) with size 1463 × 885. The historical
session used a different terminal geometry and its clip is unavailable.

The diagnostic run initially mixed 241 composited and 111 direct frames
during fullscreen startup. The six timing runs used a fixed seven-second
settling period and disabled tracing. A is the newer build and B the older.
Each cell reports a median of three runs. Paths and budget counts come from
published deltas.

| Phase | Older Render | Newer Render | Newer Chrome Video | Newer repaint |
| --- | ---: | ---: | ---: | ---: |
| Fullscreen | 0.00% | 0.00% | 14.23% | Direct |
| Covered | 29.93% | 10.04% | 16.74% | 4.59% |
| Covered pause, idle | 0.00% | 0.00% | 0.00% | No published delta |
| Covered pause, counter | 1.37% | 1.38% | 0.00% | 0.06% |
| Covered pause, scroll | 28.39% | 28.39% | 0.00% | 87.81% |
| Exposed | 0.00% | 0.00% | 15.40% | Direct |

All 3,744 published playback frames in fullscreen and exposed phases used
direct scanout. The 6,160 published frames with Foot visible used
composition, including the counter and scrolling controls.
No sampled phase reported a budget miss or an invalid engine interval.
Covered Render fell from 29.64% to 10.22%, 33.79% to 10.04% and 29.93%
to 9.93% in the three pairs. Covered frame deltas were 304/320/304 on
the older build and 336/320/320 on the newer one. Median observed GPU
frequency for each run was 1250/1033/900 MHz and 800/800/800 MHz
respectively. The median Render rate fell by 19.89 percentage points
(about 66% relative). Engine busy time cannot establish energy savings.
These percentages describe this workload and power state only.

In the separate trace, all 353 recorded covered frames submitted 1,327,104
logical pixels and retained 67,722. At scale 2 the physical damage and
repair were both 270,888 pixels across three strips. The bounding box was
5,308,416 pixels. The 16:9 video content was shorter than the 16:10 panel,
so comparing against the full panel and comparing against the submitted
video area give different fractions. No per-image expansion remained
in this steady interval. Two earlier repairs during the transition did
cover the panel.

The paused trace had no recorded GPU target for idle Foot. The numeric
counter repaired 3,540 pixels and scrolling repaired 5,179,020 pixels per
frame at the median. Both had an idle Chrome Video engine. This supplies
a reproducible source of high compositor work with decode stopped. The
cause of the historical 35.54% sample remains unknown. Preserve the
distinction between the controlled replay and the lost original capture.
