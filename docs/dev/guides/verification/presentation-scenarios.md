# Presentation scenarios

Run these commands from the repository root. Use the same native build
directory for the compositor, shell, fixture and runner. The default
test uses Linux, dbus-daemon and the normal headless graphics stack.
The client generates its own pictures. Headless here means a compositor
with a virtual output. Rendering and capture still exercise the graphics
stack. Hardware planes and physical display timing require a DRM session.

## Choose the evidence

| Question | Run | Additional runtime requirements |
| --- | --- | --- |
| Does Tessera display and update the submitted tree correctly? | Native SHM test or presentation E2E | No browser, player, FFmpeg, Python or physical DRM card |
| Does a specific DMA-BUF input render correctly? | Native test with an explicit format and card | Accessible compatible DRM node |
| Does a physical plane carry the surface? | Native bench on an isolated DRM desktop | KMS hardware and an active test session |
| What does a particular application submit? | Optional application comparison | That application and FFmpeg with libx264 |

## Quick regression

```sh
cargo build -p tessera -p tessera-shell-client -p tessera-settings -p tessera-tests --bins
cargo test -p tessera-platform --lib flip
cargo test -p tessera-wayland --lib presentation_feedback
cargo test -p tessera-tests --test integration composite_overlay
cargo test -p tessera-tests --bin tessera-presentation
cargo test -p tessera-tests --test e2e -- presentation:: reference_window_pace::
```

The native E2E suite exercises all four layouts using generated SHM pictures.
Run an individual case with `target/debug/tessera-presentation test --layout NAME`.

| Layout | Submitted tree | Capture checks |
| --- | --- | --- |
| `root` | Moving picture on the root | Full-page drawing and controls |
| `child` (default) | Centered 320×180 picture on a blue parent | Independent content and parent margins |
| `layer` | Full-size child over a transparent single-pixel root scaled by wp_viewporter | Child visibility, controls and remapping. Removal switches the root to a known blue reference |
| `cropped` | Center 240×180 source region of the same 320×180 child | Excluded strips reveal the parent and visible bars retain their source positions |

The cropped case tests a submitted Wayland viewport. A browser can reject
a candidate before sending any viewport or video buffer. Its internal
decision requires separate application evidence.

The default scene shows a moving white bar under a red reference strip.
A blue parent surrounds the video. The driver checks mapping, playback,
opaque controls, translucent controls, restored playback, removal of the
video and remapping. At each checkpoint the client waits for
`wp_presentation` feedback for the target commit before a single capture.
Pause selects the final video commit. Removal selects the parent commit.
A discard, timeout or wrong pixel fails the run. Streaming frames continue
at the requested cadence without waiting for presentation.
Pixel checks allow six code values per RGB channel. A half-alpha red over
black in this SDR pipeline produces about 188 after linear blending.
The capture reader checks the parent, strip, eight possible bar positions
and control interior. These samples detect stale phases and missing layers.
They cannot rule out a transient defect between checkpoints.

## Change one input or run the matrix

Set `card` to the accessible primary DRM node associated with the GPU being
tested. Check the machine's device mapping first. DMA-BUF cases allocate
linear dumb buffers and export PRIME descriptors. They do not take DRM
master. A driver lacking those capabilities will fail the case explicitly.

```sh
card=/dev/dri/card1  # example
target/debug/tessera-presentation test --format NV12 --card "$card"
target/debug/tessera-presentation test --format P010 --card "$card"
target/debug/tessera-presentation test --matrix --card "$card" > /tmp/presentation.jsonl
target/debug/tessera-presentation bench --format XR24 --layout root --fullscreen \
    --fps 60 --seconds 3 --repeat 3 --card "$card" > /tmp/presentation-bench.jsonl
```

The matrix selects 16 combinations across SHM, XR24, NV12 and P010,
all four layouts, 24/30/60/120 fps and windowed or fullscreen. It covers
every pair of factors. Each case
runs four playback phases. YUV carries explicit limited-range BT.709.
P010 uses left-aligned reference codes. Test full ten-bit precision with
the Optics GPU readback suite. Headless uses a 1280×720 output at 60 Hz.
A 120 fps client can submit more commits than the output presents.

### Separate mapping from playback

For each scene, `bench` first emits a one-second `mapped` row while
the first picture stays fixed. Both serial reads must equal one. That
interval can include Dock motion, panel updates and other desktop work.
It is neither an idle power baseline nor a guarantee that all animations
have ended. A zero submission count is valid here. Path expectations and
`--seconds` apply to the four subsequent playback phases only. Select
rows by phase name when comparing earlier files. Never pool the mapped
row with playback. The test and demo timelines are unchanged.

## Disposable DRM validation

For a plane, timing or DRM change, log in on an active spare text VT as
the seat user. Select the sole connector explicitly. The existing hardware
profile requests scale 2 and VRR off. Check the actual mode in the rows.
Each case owns its compositor and private bus. The runner neither changes
VT nor silently substitutes a virtual output. Use a borrowed session for
other output policies.

```sh
export TESSERA_PROFILE_CONNECTOR=eDP-1  # replace with the connected output
target/debug/tessera-presentation test --drm --layout child
target/debug/tessera-presentation bench --drm --layout child --repeat 3 \
    >phases.jsonl 2>run.log
```

Keep both files and the exit code together per invocation. To diagnose
unexpected submissions, set `TESSERA_AUTOMATION_TRACE_DIR` to a fresh
directory and `TESSERA_PROFILE_DETAIL=1` for the disposable DRM run.
Set `TESSERA_LOG_FORMAT=json` to keep multi-process trace lines intact.
This records app commits, Shell damage, renderer work and physical flips.
Headless traces include app commits and Shell damage without the DRM flag.
Keep these logs local because they can contain application identifiers.
On one output, group `tessera::scanout` feedback by flip sequence and
kernel timestamp. A single flip can present both a fixture and a Shell
panel. Count it once. Check feedback coverage, actual damage and recorder
boundaries before attributing a flip with no matching client feedback.

Run the same
native input headless first to separate general regressions from hardware
effects. Add explicit path expectations only for a known target.

## Demo and hardware validation

Start an [isolated session](vt-drm-verification.md) on a spare VT, or a
[nested desktop](../local-verification.md). Use a separate terminal for
the driver so its window does not cover the scene. Provide the exact IPC
socket, Wayland display and binaries of that empty test session. The
driver never switches VTs or quits an explicitly supplied desktop.

```sh
"$bin/tessera-presentation" demo --socket "$sock" \
    --display "$display" --format NV12 --card "$card" --seconds 3
```

Demo writes phase and submission summaries to stderr and JSON Lines to
stdout. Keep any HUD off the measured display. Use `test` with the same
arguments for capture checks, or `bench` for repetitions without capture.
The driver requires one unrotated output at the origin and even logical
dimensions for fullscreen. Use SDR and keep the pointer off sample points.

For a known hardware configuration, add `--expect-path overlay` and
`--covered-path composited` to require promotion, fallback and recovery.
These flags require a borrowed session or `--drm` and a single case. Verify the
actual driver supports the format, linear modifier, color, placement and
scale before selecting an expectation. A compositor can legitimately
reject the candidate. Inspect inventory and differences between rejection
snapshots. A cursor-only submission also breaks a strict all-frames
expectation.

## Interpret the record

Each measured phase emits one JSON object on stdout. The final stderr
line is a separate version 1 verdict for the whole invocation. Earlier
stderr lines may contain diagnostics. Require both the exit status and
the verdict. Treat missing verdicts and partial runs as unusable.

| Status | Exit | Meaning |
| --- | --- | --- |
| PASS | 0 | All requested checks and cleanup completed |
| FAIL | 1 | Invalid request, launch error, inconsistent counts or failed assertion |
| INCONCLUSIVE | 2 | Lost events, shortened interval, invalid clock, output drift or changed power settings |
| SKIP | 77 | Optional executable or requested DMA-BUF node absent at preflight |

Only PASS satisfies a required gate. Bench checks collection and requested
paths. It sets no performance threshold. For bench and media comparisons,
the runner checks readable power configuration before and after every
sample against the invocation baseline. Missing fields remain unknown.
Identical endpoints cannot exclude a temporary change. The same boundary
checks cover connector and geometry in every mode. Compare rows across
sessions separately. Keep the exact binary revision, build profile and
borrowed compositor settings with the files. The runner reports its
package version, debug assertions, kernel and trace flags. Keep traced
diagnostic runs separate from benchmarks.

Removal and remapping run after the final synthetic measurement. The runner selects `diagnose pacing --facets scanout,app_frame`
for a fixed interval. The interactive direct-scanout trigger can fire on
ordinary 30 fps playback at 120 Hz and freeze the recorder early. Discard
earlier triggered samples for rate comparisons. In older builds the wait
to retrieve the frozen trace also inflated its reported duration.

Use `report.duration_ms` for submissions and `sample_ms` for the surrounding
engine interval. Producer commits bracket the engine measurements. Never
subtract submissions from commits to infer dropped video frames. A desktop
submission can also reflect shell activity. Investigate excess submissions
with a separate damage trace before classifying them as duplicate work. The recorder
can drop events under contention. Any loss stops the run and reports the
count on stderr. Treat partial output as an incomplete run. Use `--repeat`
for planned repetitions. The recorder's gap alerts include idle
time and ordinary low-rate clients. Inspect them separately from path
assertions. Engine deltas are milliseconds per device and engine class.
They measure activity, not energy.

Schema version 2 removes the version 1 field `incomplete_trace_losses`.
It keeps `mode`, `phase`, `repetition`, `geometry`, `report`,
`inventory`, `rejections_before` and `rejections_after` in the common record.
Read `schema_version` before comparing runs. Migrate earlier synthetic
consumers from `compositor_engine_ms` to `engine_ms.compositor` and read
`details.scene` and `details.commits` for the client inputs and progress.
The additive fields `sample_start_mono_ns` and `sample_end_mono_ns`
bracket both fdinfo reads on CLOCK_MONOTONIC. Use these boundaries to
join independent power samples. Require `engine_status[process]` equal
to `complete` and the requested device and engine present before using
a delta. A changed set of DRM counters, reset or unavailable counters
leave that process map empty. An absent counter gives no evidence of idle
time. Older rows without these fields cannot certify counter continuity.

## Optional application comparisons

Both commands generate a local clip with FFmpeg and libx264. The mpv
pair requires VA-API and compares dmabuf-wayland with Vulkan gpu-next.
Only the explicit `chrome` subcommand launches a browser. Its default
launcher is the com.google.Chrome Flatpak. Pass `--browser` with one
executable name or path for a compatible Wayland Chromium build. Each
window mode gets a separate temporary profile. The executable must accept
Chromium flags, report its version, support the fixture codec and emit the
page console markers. An absent launcher skips the optional probe. An
installed launcher that cannot run the requested browser fails it. The
native tests never fall back to an installed application.

```sh
target/debug/tessera-presentation mpv
target/debug/tessera-presentation chrome
target/debug/tessera-presentation chrome --hide-video
target/debug/tessera-presentation chrome --browser chromium
```

Compare `details.browser_version`, `details.browser_app_id` and
`details.browser_launcher` before interpreting results across machines.
An executable can be a wrapper around Flatpak. The launcher field records
how the runner invoked the browser, without asserting the packaging type.

Inspect `details.vo` and `details.decoder` for mpv. Chrome reports
`details.fullscreen`, `details.decoded_frames` and `details.vaapi_initialized`.
Compare `details.window_size`, output scale and `details.viewport_css_px`
(width and height in CSS pixels). The video element uses block layout.
An inline baseline can introduce scrollbars even at 100vw by 100vh.
The runner rejects overflow, a video box that misses the viewport or a
change in viewport dimensions between measurement endpoints. The video
content may still be letterboxed inside the element.

### Locate drops during Chrome playback

The Chrome probe now emits three rows per window mode. Replace filters
for the earlier `playing` row with separate `startup` and `steady` filters.
The common v2 envelope is unchanged. Each row covers a two-second
recorder interval. The page polls every 100 ms using media time to select
the phase and the browser clock to measure elapsed time.

| Phase | Start condition | Interpretation |
| --- | --- | --- |
| `startup` | First ready window and advancing playback before 4 s | Early playback after readiness. Earlier drops appear in `details.dropped_before`. |
| `steady` | Playback advances past 4 s | Later playback in the same window and process. The name makes no guarantee about performance. |
| `paused` | Page pauses at or after 8 s and counters settle | Idle control. The starting counters include playback between the two measured intervals. |

Two consecutive markers must agree on phase, visibility and viewport.
Media time and decode count must advance together during playback and
hold steady during pause. The runner rejects a change of phase across
the measurement. Read `details.media_start_ms` and `details.media_end_ms`
to locate the actual samples. Use `details.dropped_before` and
`details.total_before` from the paused row for cumulative playback
counts. Adding the two interval deltas would omit unsampled time.
Chrome's own interval is
`details.browser_sample_ms`. Divide `details.dropped_video_frames` by
`details.total_video_frames` only when the denominator is positive.
The [browser total](https://developer.mozilla.org/en-US/docs/Web/API/VideoPlaybackQuality/totalVideoFrames)
includes dropped frames. Neither the counter nor the compositor's vblank
gaps locate the cause of a missed frame. Inspect the change in rejection
counters for unrelated desktop activity before treating pause as idle.
Decoder initialization alone cannot establish which decoder handled a
frame. Invoke the chosen build's runner directly. The Python forwarding
commands and their `--bin-dir` option have been removed. See [ADR-0345](../../../adr/0345-presentation-test-runtime.md).

For a separate diagnostic run, set `TESSERA_AUTOMATION_TRACE_DIR` to
an empty directory and repeat the probe on the private desktop. In each
compositor log, follow the test application's `event=commit` records with
`attachment=buffer`. Match each pending feedback ID to the next
`event=feedback` or `event=discard` on that window and surface. Retire
the ID before accepting reuse. A callback alone cannot establish sampling.
Keep unmatched commits separate. Check feedback latency and commit spacing
on the monotonic clock. Compare this with a Chrome media and viz trace
from the same run. Track video timestamps from
`MojoVideoDecoder::OnVideoFrameDecoded` through `VideoRendererImpl::Render`
and `VideoFrameSubmitter::SubmitFrame`. Check for `VideoFramesDropped`
near skipped timestamps. These event names depend on the Chrome build.
Presentation feedback can influence subsequent browser scheduling even
when every buffer was sampled. No Chrome trace is required for native CI.

### Compare the browser clock with physical refresh

Use `--headless-output WxH@Hz@scale` to match the physical mode and scale
on a private desktop. The default stays at 1280×720, 60 Hz and scale 1.
The backend parses the output specification. The runner rejects the option
with a borrowed desktop. Check the actual `geometry` in every row.

```sh
for hz in 60 120; do
    target/debug/tessera-presentation chrome \
        --headless-output "3072x1920@${hz}@2.0" >"virtual-$hz.jsonl"
done
```

Repeat on an isolated DRM session at each supported mode using the same
browser, clip and window sequence. Supply `--socket` and `--display` in
place of `--headless-output`. Record the compositor with
`RUST_LOG=info,tessera::app_frame=trace,tessera::scanout=trace` in a
separate diagnostic run. Compare the following clocks independently.

- Chrome's `VideoFrameSubmitter::OnBeginFrame` intervals measure requests
  to the video submitter. Compare their distribution with the video's
  frame period. A timer tick alone does not imply a video request.
- Compare buffer arrival times with `event=feedback` on the same surface.
  On DRM, `mono_ns` in the feedback record is the reported presentation
  timestamp. `sent_ns` is the server's monotonic time when sending it.
  Software outputs retain submission timing and zero hardware flags.
- Compare accepted commits with DRM `flip_time_us` on a monotonic clock.
  Require an unambiguous match on the same output. Frame ID zero cannot
  identify a unique flip. Match the connector and low 32 bits of the
  reported sequence to the CRTC event within one output epoch. When
  HW_CLOCK is set, require `mono_ns == flip_time_us * 1000`. Reject
  ambiguous matches. Several feedback objects can share one event.

Report callback timing and physical flip spacing separately. An interval
longer than one refresh is normal for a 30 fps source. A zero browser
drop count alone cannot establish even physical frame spacing.

### Locate an isolated long presentation interval

Use consecutive matched flips for **one surface on one output**. Keep
intervening flips for other surfaces in a separate list. Count a gap
once, even if several feedback objects refer to the same flip. Check
what changed in the submitted buffer. During startup, more than one
browser buffer can carry the same video frame.

1. Compare the interval between Wayland buffer commits with the interval
   between flips. The difference is the change in commit-to-flip latency
   from the preceding buffer. A server commit timestamp measures dispatch,
   so it cannot establish when the client wrote to its socket.
2. For a staged buffer, match the feedback ID in `event=promote` and
   check `acquire_ready`. The hold includes time to observe the fence.
   Compare promotion with the preceding flip's `dispatch_mono_us` and
   the new `commit_mono_us`. A flip already in flight can occupy the
   output until dispatch. Check `shell_panel=true` on intervening flips.
3. For composition compare `commit_return_mono_us` and
   `render_ready_mono_us` with the expected refresh. For fixed 30 fps
   on fixed 60 or 120 Hz, use the previous video flip plus two or four
   refresh periods respectively. This estimates remaining time. The
   driver's latch deadline is unobserved. Missing render fences on direct
   scanout give no GPU completion time.
4. If a Chrome trace is available, group `Graphics.Pipeline` steps by
   `display_trace_id` within that run. Compare `STEP_BUFFER_SWAP_POST_SUBMIT`
   to `STEP_BACKEND_SEND_BUFFER_SWAP` for the outlier and its neighbors.
   Check send order and timing against Wayland commits. There is no shared
   protocol ID across these traces. Leave ambiguous associations open.

### Check GPU completion against a fixed refresh target

For a 30 fps clip on a fixed 60 Hz output, use the previous content
flip's sequence plus two as a cadence reference. Use the timestamp for
that sequence on the same CRTC if available, including a flip carrying
only panel content. Otherwise estimate it from the nearest flip and
the nominal period and label the estimate. Do not extrapolate through
a modeset, sequence reset or variable refresh. Startup and UI updates
can repeat the same video image.

Enable `tessera::gpu_frame=trace` alongside the application and scanout
traces in **all** comparison runs. Record JSON to keep process output
separate. Match a nonzero frame ID and its recording start time within
the same run and output. Timestamp results arrive on slot reuse. Leave
uncollected samples missing. A direct scanout has no compositor GPU
sample.

| Quantity | Calculation in one monotonic time domain |
| --- | --- |
| CPU recording through submit return | `submit_return_mono_us - record_start_mono_us` |
| GPU work inside the markers | `gpu_ms` for `stage=recorded`. Nested stages overlap. |
| Time from GPU submission return to fence signal | `render_ready_mono_us - submit_return_mono_us`. Includes queue and signaling delays. |
| KMS submission margin | Target time minus `commit_mono_us`. Also check `commit_return_mono_us`. |
| Render readiness margin | Target time minus `render_ready_mono_us` for a signaled fence. |

A negative KMS start margin already explains a missed target. Check
arrival, acquire, prior flips and CPU submission before blaming GPU work.
With an early KMS submission and a late fence, examine execution and
queueing. Positive margins alone cannot prove when the driver latched
the frame. Never add GPU work to a wall interval that already includes it.

Use the same runner, mode, source, trace flags and power settings in an
A/B/B/A comparison. Sample adapter status, negotiated limits, power
profile and available throttling indicators with monotonic timestamps.
Treat a change in power source or limits as a separate run. A negotiated
power limit cannot measure consumption. Sparse samples cannot attribute
a throttle event to an individual frame.

### Separate Chrome decoding from visible composition

Run visible, hidden, hidden and visible in order on the same output.
The hidden control uses CSS visibility on the video element, keeping
layout and the foreground window intact. Check `details.video_visible`
at each endpoint and compare decoded frames per browser second. Playback
must advance in both modes. Only visible playback requires desktop
submissions. Discard comparisons if background throttling stops decode
or the decoder changes. The runner tags the generated H.264 frames with
BT.709 primaries, transfer and matrix. Check the actual frame metadata
when comparing older samples.

Compare the Chrome GPU process's Video and Render deltas independently.
A reduction with hidden video measures the combined effect of removing
visible content. It cannot split sampling, conversion, scaling and page
composition. Pause also stops decoding. Record GPU traces separately
from engine benchmarks because instrumentation affects scheduling.

For isolated Chrome tracing use the media, viz and disabled-by-default-viz.quads
categories. Check H264VaapiVideoDecoderDelegate::SubmitDecode,
VideoFrameSubmitter::SubmitFrame format and usage, then SkiaRenderer::DrawTextureQuad.
Check the Wayland DMA-BUF fourcc and dimensions at attachment for each
surface. A transparent single-pixel root plus a single full-page RGB
child still carries a composited page. A Scanout usage bit or a Viz
overlay count alone cannot establish independent video submission.

### Measure the energy cost of composition

Use the same physical output, mode, scale, browser build and clip for
each run. Turn off detailed GPU tracing. Compare these questions in
separate runs.

- For a code change, alternate builds A/B/B/A with the same presentation
  policy. Evaluate window and fullscreen playback separately.
- For direct scanout, run a single build with
  `TESSERA_PRESENTATION_MODE=composite`, `auto`, `auto`, `composite` on
  the compositor process. Compare the **same fullscreen viewport** across
  runs. Require `report.submitted_by_path` to confirm composition in the
  forced runs and direct scanout in the automatic runs. Check windowed
  playback as a control. An ordinary window and a fullscreen page
  generally require different amounts of client rendering.

Keep the optional browser probe outside the native test gate. Sample
readable cumulative energy counters separately, with monotonic timestamps
and the domain names actually exposed by the machine. Keep the compositor
and browser unprivileged. Check that timestamps bracket each measurement,
reject gaps and unhandled counter resets, and compute watts from the
energy delta in joules divided by elapsed seconds. A counter that stays
constant contributes a measured zero. A missing counter has no estimate.
Do not add overlapping domains or assign the entire platform reading
to one process.

Compare engine activity as engine milliseconds divided by `sample_ms`.
Keep client Render, client Video, compositor Render and shell Render
separate. Check playback progress, drops,
submission paths and the paused control. Compare CPU core and platform
variation with the observed change before attributing a power saving.
Report per-run readings when the direction changes between pairs.

### Locate a rejected Chrome candidate

For separate diagnostic runs on the same local fixture, enable Chrome's
`disabled-by-default-histogram_samples` trace category. Restrict analysis
to a stable playing interval fully covered by the trace. Compare
`Viz.DisplayCompositor.OverlayNumProposedCandidates` and
`Viz.DisplayCompositor.OverlayStrategy` with the attempted, failed and
promoted counts under `Compositing.Display.OverlayProcessorUsingStrategy`.
Each sample counts candidates for one processing pass. Multiple strategies
may propose the same texture. Decode the strategy enum against the trace
revision. Under [Chromium 159](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/components/viz/common/display/overlay_strategy.h#18),
1 means no strategy used, 6 means all failed and 7 means threshold rejection.

With delegation enabled in the disposable client, isolate strategies with
`--enable-hardware-overlays=single-fullscreen`, `single-on-top` or
`underlay` one at a time. Compare the protocol attachments with the
default strategy set. A failed WaylandOverlayManager check for z-order 0
locates a browser-side rejection before any KMS test. It does not identify
the precise rejected field. Keep experimental switches out of normal runs.

## Isolate plane churn and long flip intervals

For an isolated DRM session enable
`RUST_LOG=info,tessera::scanout=trace,tessera::app_frame=trace,tessera::flip_detail=trace`.
Check `overlay-blocker` role, bounds and target. During clear and restored
NV12 phases compare placement activations with the number of frames,
Primary recording events and compositor Render deltas. Repeated activation
of an unchanged placement warrants investigation even if every submission
is labelled Overlay. See [ADR-0346](../../../adr/0346-video-plane-visibility-and-commit.md).

For local synthetic content only, capture `WAYLAND_DEBUG=client` in the
isolated client. Protocol logs may contain sensitive data. Measure the
realtime to monotonic offset before and after sampling. Match buffer
commits by client, surface, presentation feedback ID and occurrence in
order. Discard ambiguous matches and clock jumps. Follow server commit,
promotion, GPU submission where present, KMS ioctl and kernel flip time.
Use CRTC and flip sequence for the physical event. A zero frame ID has
no renderer sample. Check that the feedback was sent after the matching
event was dispatched. The kernel's timestamp and userspace dispatch time
can differ. Client request logging cannot establish socket write completion.
