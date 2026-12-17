# Reading overview pacing traces

Use the [verification procedure](../verification/overview-pacing.md) to
produce a sample with the matching backend. Keep each compositor, connector,
mode, workload and trace level separate. All times below use microseconds
unless a unit is specified.

## Render starts and nested callbacks

An interval joins two consecutive continuing frames strictly inside the
transition. Inspect CPU duration, delayed GPU timestamps matched by frame
ID, callback wait and callback receipt to render start separately. These
periods overlap. GPU spans can include scheduling delays. A long interval
exceeds 1.5 frame budgets. Inspect missing samples and callback timeouts.
Tracing adds overhead and render starts cannot establish physical cadence.

For an optional same-machine observation during a nested run, sample the
fixed-refresh host with its matching CLI in another terminal. Stop the watch
after the run. Select the connector carrying the nested window.

```sh
tessera --json system frame-stats --watch 100 > /tmp/overview-host.jsonl
python3 scripts/overview_pacing.py /path/to/nested.sample --backend nested --last 256 \
  --host-stats /tmp/overview-host.jsonl --connector eDP-1
```

The watch retains only the latest multi-cycle gap. Count completed callback
waits containing the first estimated intervening vblank of a sampled gap.
Repeated observations of one gap count once per wait. A missing match is
inconclusive. The host can present other clients during the same interval.
Use a native commit trace to establish per-frame presentation.

## Native scanout and completion

The post-commit record identifies the rendered overview progress and frame.
The collector matches that frame to its kernel page flip on the same output.
An interval requires adjacent flips inside the transition on a continuous,
monotonic CRTC timeline. Counter rollover is valid. The collector excludes
unmatched flips and endpoints and reports unmatched transition commits.
The flip-to-host-entry interval runs from the preceding physical flip to
the next frame entering the display backend. It includes wakeup, preparation,
recording, submission and fence export. It excludes the subsequent KMS call
and need not include all GPU execution. Report its sample count separately.
Frames queued before the previous flip do not have this serial interval.
The single-cycle and gap ready margins measure the time from the render
fence signal to the first expected vblank in each interval. Positive means
early. This boundary is an estimate for gaps. A positive margin does not
guarantee the driver could latch the image. Lightweight traces normally
supply fence timestamps only for gaps. GPU records supplement matching
single-cycle flips without adding intervals.
Inspect missing samples before interpreting the result. Intervening vblanks
count refreshes between displayed frames. Paused gestures and variable refresh
can produce intentional gaps, so measure gesture feel separately. Neither
kernel events nor framebuffer timestamps measure finger-to-photon latency.

Compare `completion_margin` in `single_cycle_work` and `gap_work`. For each
frame, subtract the later of KMS return and render readiness from the first
expected vblank. Negative values indicate work outstanding at that boundary.
Use the lower percentiles to see how little time remained for the tightest
frames. Do not tune a fixed presentation lead from this distribution. It
conditions on the observed outcome and the two populations can overlap.

Use `completion_bands` to compare outcomes at similar margins on a fixed
refresh output. Each band includes its upper bound in microseconds and
excludes the previous bound. The first band includes zero and all negative
margins. The last has no upper bound. Classification precedes rounding.
Divide `gap_intervals` by `intervals` only for nonempty bands. The analyzer
withholds the entire table if any measured interval lacks paired completion
times, since lightweight traces preferentially sample gaps.

Within each band, `fence_later`, `kms_return_later` and `tied` count all
intervals by which event came last at trace precision. The signed
`ready_minus_commit_return` distribution reports that separation for each
outcome. A positive value means rendering completed after the nonblocking
KMS call returned. This interval can include GPU queueing and execution.
Neither event identifies the display engine's latch. Keep modes, trace
settings and repetitions separate when comparing results.

## Damage and repaint

Read `repaint` under both `single_cycle_work` and `gap_work`. The CPU record
identifies the incoming damage, the target delta after composition policy,
and the repair required by the acquired image. These are three decisions.

| Field | Interpretation |
| --- | --- |
| `scope_samples`, `missing_scopes` | Intervals with all three decisions, and those without them |
| `full_repaints` | Explicit full-output repaint decisions |
| `expanded_to_full_target` | Partial or empty input became a full target delta |
| `expanded_to_full_repaint` | Partial or empty target delta became a full image repair |
| `area_samples`, `missing_areas` | Intervals with and without matching pixel counters |
| `damage_px`, `repaint_px`, `output_px` | Sums for the target delta, acquired image repair and output over the same area samples |

Divide pixel sums by `output_px` only with positive coverage. Each sum uses
one observation per output and frame, regardless of the number or order of
GPU query results. A lightweight trace can have complete scope counts and
no area samples. Conflicting or out-of-range pixel counters invalidate a
trace. Rectangular areas are summed and capped at the output size. They
do not count shader invocations or overdraw.

If both groups already enter with full damage, inspect the earlier scene
decision and the cost of drawing the scene. Image-history repair cannot
explain a difference in repaint extent in that case. For a late expansion,
compare the acquired image index and its history. Use the frame slot only
for collecting delayed timestamps.

## CPU and dispatch

Even in lightweight traces, `host_entry_minus_previous_dispatch` measures
the signed interval from dispatch of the preceding flip to entry into the
host presentation path. It includes preparation, recording and export and
can be negative for overlapping frames. Compare it with the dispatch offset
to separate delayed event handling from work after dispatch. The
`draw_desktop` distribution matches CPU desktop drawing to the same frame
ID. This is a subset of recording work, so do not add it to the interval.

Compare `previous_dispatch_minus_flip`, `record_start_minus_previous_dispatch`
and `record_start_minus_previous_flip` within each group. These are signed
microseconds. Use the preceding flip event on the same CRTC even when its
dispatch timestamp precedes the reported vblank or recording overlaps
dispatch. The last metric measures the combined offset per frame. Never
add percentiles to reconstruct it.

For a detailed pass, use `--require-iterations` to match each submission to one
render iteration. The first stage after host dispatch processes Wayland
clients, including session lock requests. Preserve its ordering before
readback or input. The analyzer reports the time to enter this iteration,
then `wayland_dispatch`, `iteration_preparation`, `input_and_queue` and
`render_start_to_record` in microseconds. The last interval includes
damage assessment, plane planning and target acquisition. Multiple outputs
can share preparation. An earlier iteration can process client commits while
a flip is pending, so the final dispatch cost alone cannot measure all client
work between flips. Missing or partial matches stay out of these samples.

## Missed boundaries

For each multi-cycle gap the analyzer estimates the first intervening vblank
from the elapsed time and sequence delta. It counts host entry, KMS commit
start and render fence signals at or after that boundary independently.
Late gap metadata must match the same output, CRTC, frame and sequence.
Missing fence times stay unknown. These indicators overlap and the driver
can require an earlier latch deadline. They cannot establish causality.

For gap frames, `gap_host_to_commit` measures elapsed microseconds from
display backend entry to the start of KMS submission. `gap_ready_minus_commit`
reports the signed render fence signal time relative to that same submission
start. A negative value means rendering was already ready. GPU work can
overlap CPU preparation, so this offset cannot measure GPU duration. Both
distributions exclude missing commit timestamps and commits preceding host
entry. Only the second requires a fence timestamp. Compare sample counts
before interpreting percentiles across runs.

Sample `commit_return_mono_us` immediately after successful KMS submission,
before resource cleanup. `gap_commit_duration` includes any synchronous
retry. `gap_commit_return` counts returns at or after the estimated boundary
and separates missing or out-of-order timestamps, including older traces.
When both the return and fence precede that boundary, `gap_both_early_margin`
measures the time left after the later event. A nonblocking return confirms
kernel acceptance only. Do not infer a fixed hardware deadline from this
subset of missed frames.

## Vulkan and uploads

With `tessera::gpu_frame=trace`, compare `single_cycle_work` and `gap_work`
on the same output. The analyzer joins delayed Vulkan queries by frame ID.
`record_start_to_submit_return` measures wall time on the CPU through
submission. `gpu_recorded` spans the frame command buffer's outer timestamp
pair and excludes separately submitted upload commands. `gpu_desktop`
measures the nested desktop pass, including shell chrome when merged into
that pass. It does not isolate individual window draws. Compare it with
`gpu_recorded_minus_desktop`, computed only for matching frames on that
output. The two timestamps have microsecond reporting precision. Check the
sample counts before interpreting a missing or near-zero difference.
`ready_minus_submit_return` is the signed offset from submission return to
the render fence signal. These intervals can overlap. Subtracting their
percentiles cannot isolate queue delay. Use lightweight traces for pacing
comparisons and expect missing queries when the final slot is never reused.

For a diagnostic run enable CPU, scanout and GPU traces together. Continue
recording past the last transition to collect delayed queries. Run
`python3 scripts/overview_pacing.py trace.log eDP-1 --require-gpu` to reject
missing GPU pairs. Each group reports its own `missing_gpu` count.
`submit_return_margin` measures time left at submission return until the
first estimated refresh boundary. `post_submit_residual` subtracts the
recorded GPU duration from the fence offset **for the same frame** before
computing percentiles. It can include other commands, queue delays, fence
signalling and overlap with submission. Preserve negative values. Only
frames with all three observations contribute to this distribution.
Actual hardware latch deadlines remain unobserved.

Add `--require-uploads` to that DRM command for a run with Optics upload
timestamps. `gpu_upload_batches` sums the top-to-bottom timestamp spans
of graphics upload batches first recorded during the frame. Nested scopes
share a submission. An empty frame contributes zero. `missing_uploads`
counts absent measurements separately. A zero can also mean that all
texture work ran before frame acquisition, including early SHM repair.
Unbatched transfers are outside this sample. Upload and drawing spans can
overlap each other and CPU recording. Do not add their percentiles or
interpret the difference from fence latency as queue wait time.

## Optional Intel GT sampling

On i915, collect a separate time series for the rendering GT and the
compositor frame thread. Select the actual device and thread for the
session. Keep the GT reader outside the compositor. For example, during
the same fixed-refresh diagnostic pass run the following commands with
the frame TID in `FRAME_TID` and the matching compositor log in `LOG`.

```sh
python3 scripts/overview_i915.py /sys/class/drm/card1/gt/gt0 "$FRAME_TID" \
    --mode all --seconds 15 --period-us 3000 > gt.jsonl
python3 scripts/overview_pacing.py "$LOG" eDP-1 --require-completion --i915 gt.jsonl
```

Use only samples entirely within the first expected refresh period,
including for gaps. Report covered intervals separately. Frequency
statistics aggregate per-frame medians. Count zero readings separately
from active MHz. A throttle flag is a sampled observation and cannot
identify the cause of a miss. The scheduler wait delta spans only the
first to last reads within each period and requires two samples.
No power draw is inferred.

Use `i915.overall` for comparisons across loads. It includes both timely
and missed intervals, so changes in the relative sizes of those groups do
not require combining percentiles. Compute `active_minus_requested_mhz`
from nonzero readings in the same sample before taking per-frame medians.
The two registers are read sequentially. `reason_frames` counts any
observation per interval. `reason_on_every_read_frames` requires at least
two reads and the same reason on every one. Compare it only against
`multi_read_frames`. Sampling does not establish uninterrupted throttling.

When the frame trace also includes Vulkan desktop queries,
`i915.by_desktop_duration` groups intervals by desktop GPU time relative
to the measured period on that CRTC. The upper limits are half a period
and one period, inclusive. Longer passes and missing queries have separate
groups. Each group reports all intervals, gaps and sampler coverage. Match
queries by frame ID after slot reuse. Even for long passes, sample only
the first period so a missed refresh does not grant a longer observation
window. These readings describe the GT during that period. They cannot
establish the clock rate throughout a particular command buffer.

Reading GPU registers can change the measured cadence. Alternate passes
without the sampler and with `--mode cpu`, `frequency`, `throttle` or
`all` in balanced order under the same workload. Keep priority, display
mode and tracing consistent. Use uninstrumented runs for acceptance.
Polling the GT to sustain clocks would perturb power management and
introduce an unnecessary driver dependency into presentation.
