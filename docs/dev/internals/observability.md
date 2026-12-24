# Observability

How tessera logs, how to control it, and the level discipline contributors are
expected to follow. The architectural decision is
[ADR-0079](../../adr/0079-tracing-based-observability-seam.md).

For a compositor that exited before a live capture completed, see the
[session failure diagnostics handoff](investigations/session-failure-handoff.md)
for the incident evidence and proposed recovery work.

## The seam

Most crates emit through the standard `log` facade; code that needs
structured, correlated fields uses `tracing` directly (the damage pipeline is
the current example). Each first-party binary installs a `tracing`-based
subscriber through the shared `tessera-env` crate before doing anything else:

```rust
fn main() {
    tessera_env::init("info");
    // ...
}
```

The subscriber bridges `log::` records into `tracing`, so existing
`log::{error,warn,info,debug}` callsites are captured with span context
without rewriting them. Structured spans are added with the `tracing` crate
where request or lifecycle correlation is worth it (see
[Spans](#spans)).

## Configuration

All output is written to stderr so journal capture is uniform.

- `RUST_LOG` — a `tracing_subscriber::EnvFilter` directive. Examples:
  `info`, `debug`, `info,tessera_platform::drm=trace`,
  `warn,tessera_wayland=debug`.
- `TESSERA_LOG_FORMAT=json` — emit machine-readable JSON for log aggregation.
  Any other value (or unset) selects the human-readable text formatter.
- `NO_COLOR` — disable ANSI color, matching the convention honored by
  `env_logger` and most CLI tooling. Color is also auto-disabled when stderr
  is not a TTY.

Each binary passes a sensible default used when `RUST_LOG` is unset: `info`
for long-running services (`tessera`, `tessera-idle`, `tessera-lock`,
`xdg-desktop-portal-atrium`) and `warn` when `tessera` runs a
one-shot management command.

## Nested workflow

The default nested loop is quiet enough to read:

```bash
cargo run --locked -p tessera
```

To trace the DRM backend or a specific subsystem without flooding the
console, scope the filter:

```bash
RUST_LOG="info,tessera_platform::drm=debug" cargo run --locked -p tessera
```

## Log levels

Use the standard pyramid. The default `info` run should read like a concise
narrative of significant events, not a per-request trace.

| Level | When |
|-------|------|
| `error` | Something is broken and needs attention now (a subsystem cannot start, a fatal invariant failed). |
| `warn` | An unexpected condition that operation survived but that a maintainer would want to see — once, not per retry. |
| `info` | Process and session lifecycle: startup, shutdown, output added/removed, session locked/unlocked, a settings or policy reload applied. One-time or user-driven, not per request. |
| `debug` | Per-request flow, routine recovery, retries, fallbacks, and detailed diagnostics. The level you turn on when something needs investigating. |
| `trace` | Very detailed, often per-frame or per-buffer. Reserved for deep debugging. |

Downgrade, do not silence. If a record fires on a hot path or on every retry,
it almost certainly belongs at `debug`, not `info` or `warn`. A transient or
recoverable failure that the code already handles (a D-Bus method declined, a
fallback taken, a pick cancelled) is `debug`; reserve `warn` for conditions
that indicate the system or one of its dependencies is misbehaving.

When adding a record in a hot loop, prefer a `debug` or `trace` level so it is
elided at the default `info` level and free in production.

## Spans

Spans correlate the events of one logical operation across functions. Add
them with the `tracing` crate, and only where the correlation is worth it —
typically request- or lifecycle-scoped work, not every function.

```rust
let _span = tracing::debug_span!("ipc", kind = "system_control", ?action).entered();
```

Prefer `debug_span` (elided at the default `info` level) for anything that
could run frequently, so instrumentation is free unless someone raises the
filter. Events emitted through `log::` inside an entered span are captured
into that span automatically via the bridge.

## Damage diagnostics

The damage pipeline emits structured `tracing` events under the
`tessera.damage.*` target namespace. They are `trace`-level (per commit or per
frame), and the field expressions are gated with `tracing::enabled!` so a
disabled trace costs nothing.

Enable them with a prefix filter:

```bash
RUST_LOG="info,tessera.damage=trace" TESSERA_LOG_FORMAT=json \
  cargo run --locked -p tessera
```

| Target | Event | Key fields |
|--------|-------|------------|
| `tessera.damage.commit` | `commit.decision` | `surface`, `window`, `generation`, `buffer_set`, `damage_reported`, `geometry_revision`, `damage_space_changed`, `unknown_full`, `buffer_extent`, `frame_damage`, `surface_damage`, `buffer_damage`, `committed_damage`, `committed_full` |
| `tessera.damage.shm` | `shm.snapshot` | `surface`, `window`, `generation`, `width`, `height`, `transform`, `buffer_scale`, `viewport_src`, `viewport_dst`, `surface_extent`, `damage_reported`, `unknown_full`, `geometry_revision`, `reason`, `surface_commit_rects`, `buffer_commit_rects`, `mapped` |
| `tessera.damage.assess` | `damage.surface` / `damage.visibility` / `damage.assess` | per-surface `id`, `generation`, `damage_full`, `damage_rects`, `placement`; aggregate `surfaces`, `rects`, `area` |
| `tessera.damage.upload` | `shm.upload` | `id`, `window`, `generation`, `full`, `damage_rects`, `mode` (`full`/`partial`/`none`), `box_*` |

Every event carries `metric` and `count = 1`. A tracing layer can therefore
treat them as counters without a second telemetry type:
`commit.full`, `shm.snapshot.unknown_full`, `shm.upload.none`, and so on. The
`reason` field distinguishes `unknown_full`, `snapshot_mismatch`,
`reported_empty`, and `incremental`; do not infer the reason from the rectangle
count alone.

`window` is the stable `WindowId` when the surface belongs to a toplevel;
`surface` is the Wayland resource pointer used as the renderer cache identity.
Use both: the pointer correlates with `SurfacePixels::id`, the window id
correlates with user-visible clients.

---

## Previous session diagnostics

After logout or an unexpected exit, use a TTY or the replacement session.

```sh
tessera doctor --previous
tessera --json doctor --previous
```

The query selects the last completed `tessera.service` invocation in this
boot's last 24 hours. A clean stop counts. Start, end and stall times use
monotonic microseconds. `exit_unix_us` gives the wall-clock exit timestamp.
The query needs no Wayland socket. Bare `doctor` still queries the live session.

Read `termination` first. A manager result of `signal` and a SIGKILL exit
can coexist with `unknown_sigkill`. Check `evidence`, `hypotheses` and
`missing_evidence` before assigning a cause. Victim and sender events
must fall within the selected lifetime and the five seconds before exit.
GPU reset or ring timeout observations require a kernel line naming
the compositor PID within five seconds of the last frame warning.
A service OOM counter can include a helper. A preceding SIGXCPU or a
slow frame cannot establish that the realtime hard limit killed the process.

Each journal read has a two-second deadline and a 512-record, 4 MiB cap.
`sources` distinguishes `zero` matches from `permission_denied`,
`unavailable`, `timeout` and a `bounded` result at the record cap.
An expired lifetime lacks a start in the available window. A gap report
can be a successful query. Check for a null `invocation_id` in scripts.

### Recording pressure before a failure

Run `tessera doctor --record` in a TTY or SSH session that can survive
graphical teardown. It samples the current systemd main PID directly,
stops on process replacement and exits on storage failure. Restart it
for the next invocation. No recorder starts automatically. A regular
`system frame-stats --watch` stream lasts only while that client runs
and writes no history.

The recorder rotates 300 one-second slots under
`${XDG_STATE_HOME:-$HOME/.local/state}/tessera/session-pressure`.
Slots are private, atomically replaced and capped at 8 KiB each.
They persist until overwritten or removed. Damaged samples are skipped.
The history reader checks boot, invocation, PID, process start ticks
and monotonic bounds. A nonzero host memory full avg10 sampled within
one second of the last frame warning is flagged separately from causality.

In JSON, `host.pressure.memory` contains PSI some/full avg10 percentages
and cumulative microseconds. Swap rates use pages per second.
`oom_kill_delta` covers the host, `major_faults_delta` covers the process,
and `host.compositor_swap_kib` complements RSS and locked memory in KiB.
`host.pressure.service` covers the service ancestor of the PID's cgroup v2
membership. It includes memory and swap bytes, PSI, hierarchical and local
memory events, scanned and reclaimed pages, and CPU throttling in µs.
First observations, unavailable counters and resets have no valid delta.
Compare effective policy and priority under `frame_thread` with the sampled
RTTIME limits and any watchdog installation and demotion reports.

### Additional evidence

`doctor --previous --evidence PATH` accepts up to 8 KiB of operator-verified
JSON. Copy the report's `boot_id`, `invocation_id`, and numeric `pid`.
Include `start_ticks` where available. For a measured host pressure window
include `host_pressure_window_us` as two monotonic endpoints. A window
straddling the restart is labeled separately.

For an independently verified [signal trace](../../how-to/bare-metal-drm.md#investigate-a-compositor-killed-by-signal-9),
supply numeric `signal` (9), `signal_us` and a userspace `sender_pid` with
optional `sender_comm`. Set `realtime_hard_limit` to true only when a
kernel trace identifies that fatal path. This input is trusted and is
not a raw perf transcript. Conflicting sources leave the cause unknown.
See [ADR-0337](../../adr/0337-previous-session.md).

---

## Frame Telemetry, Native Flight Recorder, and Zero-Interference Observation

Per-frame execution timing, retry visibility (`retry_frames`, `max_retry_streak`),
and KMS bypass counters are collected in-memory on every session with zero heap
allocation, zero file I/O, and zero visible pixels (ADR-0292, ADR-0329). The
compositor never reads `/proc` or `/sys` on its frame thread; host CPU, Linux
PSI, memory, and GPU frequency/engine metrics are sampled externally by
`tessera doctor` and `tessera system frame-stats`:

```bash
# Instant live health check (frame stats, retry storms, vblank gaps, RT scheduling)
tessera doctor

# Zero-restart multi-facet Flight Recorder capture + native Rust root-cause diagnosis
tessera diagnose [stutter|direct-scanout|pacing|full] [--duration 10] [--out /tmp/bundle.json]

# Inspect the in-memory 256-frame blackbox + recent stalls after a test
tessera system frame-stats

# Stream live aligned frame, bypass, GPU, CPU, PSI, and memory metrics (SSH / second monitor)
tessera system frame-stats --watch 500

# Headless zero-window background JSONL recording during fullscreen direct-scanout tests
tessera system frame-stats --watch 500 --json > /tmp/tessera-trace.jsonl &
```

The native Flight Recorder (`tessera-telemetry`, ADR-0329) stays completely
dormant until armed via IPC (`FlightRecorderStart`): disabled hot-path probes
reduce to a single relaxed atomic bitmask check (`[INV-ARCH-184]`), active
recording writes fixed-size `Copy` events via non-blocking `try_lock`
(`[INV-ARCH-185]`), and leases expire fail-closed after at most 60 seconds
(`[INV-ARCH-186]`).

The **GPU targets** line compares the physical damage submitted at image
acquisition with the repair scope of the acquired image. Both are percentages of all acquired
target pixels over the last 256 frames, weighted by target size. Read
`damage_px_window`, `repaint_px_window` and `target_px_window` in JSON.
Each scope sums rectangle areas capped at the target size. A reused image can
require older deltas too. A prepared static background can reduce initial
damage to the foreground. An acquired canvas pass with an empty scope
repaints its entire target. Direct scanout and plane-only flips contribute zero
to all three counters. With no acquired targets the CLI omits the line.
These values describe requested rendering work. Use the engine counters for
GPU utilization and GPU timestamps for stage costs.

To diagnose a covered video, log to a file with the observer hidden. Compare
the same clip fullscreen, partially covered with an opaque window, and paused.
Allow a full window of frames for each steady phase. Pausing can stop the
window from advancing, so also check the cumulative frame count. For stable
content commits, `tessera.damage.assess=trace` emits `damage.visibility`
with `submitted_area` and `visible_area` before and after occlusion in logical
pixels per surface. These sums precede region merging, scaling and per-image
repair. They exclude structural changes and offloaded updates.

#### Repeatable covered-video comparison

For the automated Chrome trial, per-client DRM sampler, and interpretation
of paused controls see the [video GPU handoff](investigations/video-gpu-handoff.md).
The following mpv procedure is an independent synthetic control.

Run both builds with the same output size, scale, frame rate and material.
A nested session exercises composition in isolation. A DRM session can also
switch presentation paths, so record the path counts with every sample.
Use a private session with a 1280 × 720 output at scale 1 for this example.
Set `RUST_LOG=info,tessera.damage.assess=trace,tessera::gpu_frame=trace` on
the compositor and keep its logs outside the test display.

```bash
mpv --no-config --no-audio --no-osc --vo=gpu --gpu-context=wayland \
    --hwdec=no 'av://lavfi:testsrc2=size=1280x720:rate=60' &
foot --config=/dev/null --window-size-pixels=1050x580 sleep 90 &
tessera --json window list
```

Place the player behind the terminal using their actual window IDs. The
commands below assume the player mapped first as window 1 and Foot as 2.

```bash
tessera window geometry 1 0 0 1280 720
tessera window geometry 2 29 26 1180 650
tessera window focus 2
tessera --json window list
tessera --json system frame-stats --watch 500 > /tmp/tessera-covered.jsonl &
```

1. Confirm the client surface bounds in `damage.surface`. Foot can round its
   size to a character grid. Let transitions settle and record at least 256
   frames. Check whether `damage.visibility` excludes the opaque interior.
   Compare `repaint_px` with `output_px`. The bounding box of four border
   strips can still span the whole screen.
2. Pause playback while the terminal stays in front. On an otherwise idle
   display, confirm that the cumulative count stops advancing. A nonzero
   rolling percentage can describe the last active frames.
3. Resume playback and minimize the terminal. Check for stale pixels at the
   former edges and confirm that a full-screen update covers the whole output.
   Repeat with translucent content to verify that video shows through.
4. Alternate build order, avoid compiling during measurement, and compare
   medians. Keep the player, terminal and observer separate from the
   compositor's process counters. This synthetic clip exercises presentation
   and omits hardware video decoding. Native Chrome playback and KMS
   activation require a separate [hardware run](../../how-to/kms-overlay-validation.md).

The dispatch-to-render stage measures elapsed time from host dispatch return to
render start in the submitting iteration. The render execution total remains
separate. On DRM, each snapshot includes the latest observed flip for each
output, the kernel flip sequence, and the interval since that CRTC's preceding
observed flip. This interval can include idle time. Commit-to-flip starts at
atomic commit entry and uses the kernel's flip timestamp when the card reports
monotonic timestamps. The compositor also reports 128-sample per-CRTC timing
windows for commit-to-flip and flip intervals. The observer reads the frame
thread's effective policy, realtime priority, nice, and Linux runqueue wait
counters from procfs where available.

The JSON response retains `frame.output_flips[].flip_mono_us` and
`last_vblank_gap` per connector and CRTC even with tracing disabled. A gap
records the ending sequence, vblank distance, interval and kernel timestamp.
An output can sleep while idle. To attribute a gap to a window, join its
buffer and presentation feedback to both physical flips. Sequence reset,
time discontinuity and output reinitialization start a fresh history.

When a frame exceeds `compositor.scheduling.watchdog_ms`, the compositor logs a
single `WARN` line containing the exact stage breakdown (`cursor`, `shell`,
`acquire`, `render`, `submit`, `commit`, `sync_wait`, `other`), presentation
path (`direct_scanout`, `overlay`, `underlay`, `composited`, `cursor_only`),
and diagnostic flags.

### GPU frame samples

Set `RUST_LOG=info,tessera::gpu_frame=trace` when launching a development
compositor to record GPU timestamp ranges for desktop composition, backdrop
capture and filtering, output transforms, and mirror and union blits. Samples
carry the original `assessment` from the client damage tracker and the
acquired `image_index`. Join visibility records on the former. The query
`slot` can be reused for different swapchain images. Samples also
include the connector, a frame ID unique to the compositor process, the
original frame's damage pixels, and repaint pixels after image-history repair,
plus `repaint_rects` and `repaint_bbox_px` so separated dirty regions (such as
a window and a bottom dock) remain distinguishable from contiguous repaints.
The union surface uses `target=union`.

The renderer owns timestamp capacity, nesting and upload retirement.
Tessera associates the returned labels with the previous submission on
that surface and slot. Replacing the surface discards that association.
Never carry it across outputs. The [repaint report](investigations/overview-pacing.md#damage-and-repaint)
joins CPU decisions and delayed pixel counters by output and frame ID.
Keep the SHM snapshot ownership boundary in [ADR-0323](../../adr/0323-shm-snapshot-storage.md)
when interpreting transfers. Work submitted before frame acquisition can
be absent from `upload-batches`.

Optics returns the measurements when it reuses a completed frame slot.
`sample_age_us` is the time from the original recording to collection.
Stages can overlap on the GPU. `recorded` spans the compositor's recording
and includes its inner stages. Completed output-target flips log the same
frame ID alongside the KMS flip sequence and kernel timestamp, including
flips that follow a cross-device staging copy.
`render_ready_mono_us`, when present, is the kernel monotonic timestamp of
the last signal in the sync file supplied to the DRM plane as `IN_FENCE_FD`.
The trace reads it after the flip without waiting. A signal after the target
vblank puts buffer readiness beyond that refresh. If the fence signaled
earlier, identifying the display engine's programming or latch deadline
requires driver evidence for the same CRTC and refresh sequence. [Linux DRM explicit fencing](https://docs.kernel.org/gpu/drm-kms.html#explicit-fencing-properties)

Stage results can appear after the flip because a later acquire collects the
queries. Keep trace logging off for baseline pacing measurements.

### Following one application's frame to scanout

The Tessera reference window records the callback or initial configure that
authorized each numbered picture, its buffer commit, its presentation feedback
object and both feedback timestamps. The strict physical check follows each
serial through its window to one KMS flip and reports the hardware vblank delta.
Use the same executable in private-socket CI and on a spare VT. A complete
recorded VT2 window can also be replayed offline. [Reference client and replay commands](../../../tests/README.md#window-update-pacing)

For overview motion, use the [controlled profile](../guides/verification/overview-pacing.md)
and [timing field reference](investigations/overview-pacing.md). Keep client commits,
render starts, CPU durations and KMS flip intervals separate.

`tessera::wallpaper=trace` places the worker's texture upload and the
frame thread's scene installation on the same monotonic clock as the window
commits. Upload events record the transport, image counts and result.
Successful activations record the installed source. The reference runner
checks the requested source and its installation time during a live reload.
The report retains these events on passing runs as well as on missed flips.

`tessera::cpu_frame=trace` records the initial framebuffer baseline, the
number of painted foreground regions, and whether a window membership change
required a full repair. Compare the per-output input damage with the GPU
sample's `repaint_px` to see how damage carried over to another ring slot.
`tessera::shell_frame=trace` records the shell panel's configured dimensions,
output, buffer origin and extent, swapchain pixel dimensions, scale and paint
bounds when its geometry changes. The server also records whether an arriving
panel DMA-BUF is its first buffer and whether its acquire fence held it back.
These records have `kind=state`. Shell call intervals have `kind=span`.
A `kind=damage` entry records a component considered in the repaint
assessment and its logical regions. An empty list contributes no damage.
A full repaint can end the assessment early. Confirm a buffer submission
with `stage=panel_buffer` and presentation with `shell_panel=true`.
Use `TESSERA_LOG_FORMAT=json` for a shared compositor and shell log to
avoid interleaved text records.

For a per-window CSV with kernel flips, start a development compositor with
`RUST_LOG=info,tessera::app_frame=trace,tessera::scanout=trace`. Together
these targets record render readiness for each identified output frame, even
when other windows keep the output flipping. Each flip performs at most two
nonblocking sync-file queries. Use `tessera::gpu_frame=trace` for GPU stage
timings. The `app_frame` target records the root toplevel's Tessera window ID and app ID,
the client's wire `wl_surface` ID and its current buffer generation. Each
commit lists the feedback objects requested for it. A `promote` event reports
how long a staged dma-buf waited and whether its acquire was ready when
promoted. On this trace path the server also reads the existing acquire
sync file without waiting. For `acquire_ready=true` and
`acquire_status=signaled`, subtract `acquire_signal_mono_us * 1000` from
`latched_ns` to measure how long after the last fence signal the buffer
became current. This includes dispatch and latch work. `mono_ns` can be
the start of a batch of readiness checks. Missing timestamps and commits
that never staged have no measured acquire delay. A `discard` closes the lifetime of superseded or unmapped feedback.
Callback events include the count and whether the surface was visible.

With `tessera::app_frame=trace,tessera::scanout=trace`, a native output
submission records the CPU recording start, submit return and time spent in
the submit call, including the final frame in a slot. Its kernel flip carries
the connector, CRTC, sequence, clock validity and dispatch observation. This
lightweight mode avoids GPU timestamp queries. Detailed GPU measurements
arrive when their slot is reused. The per-window verifier requires measured
monotonic KMS timestamps on the requested connector.

Add `tessera::shell_frame=trace` to the same `RUST_LOG` to see the desktop
panel's side of a missed refresh. Each completed host call records the shell PID,
stage and `CLOCK_MONOTONIC` start and end in nanoseconds. `catalog_upload` covers
texture creation. `catalog_install` includes publishing the new catalog and
releasing the old cache. `panel_prepare` covers building the scene and
flushing the associated icon and glyph uploads. `panel_canvas_end`, `panel_submit` and `panel_present`
time the corresponding Optics calls. The shell reads the clock only when this
trace target is enabled. Actual scanout still comes from the kernel flip.

With `TESSERA_LOG_FORMAT=json`, each process writes one complete JSON log line
per record. Time overlap between `tessera::shell_frame` spans and physical
`tessera::scanout` gaps identifies which work to investigate; an ioctl trace or
an isolated control can then test whether that work delayed the output.

The `feedback` event gives the advertised monotonic timestamp, the
Wayland presentation sequence, the owning connector and its accepted output
frame. `frame=0` means the path had no correlated output frame. The sequence
is shared by feedback for one submission. A client can reuse its feedback
object ID as soon as its previous lifetime ends.

On native DRM outputs `tessera::cpu_frame=trace` records exclusive CPU wall
times for query collection, scene preparation, backdrop capture and filtering,
opening the desktop pass, drawing, ending the pass, output transformation and
closing timing markers. Drawing includes separate desktop, chrome and overlay
times whose sum is `draw_us`. The frame ID joins these to the corresponding flip.
A `stage=wallpaper_activate` record measures the monotonic start and end of
wallpaper activation on the frame thread. The reference report identifies
activations overlapping a missed physical interval. Detailed SHM update logs
on `tessera.damage.upload` include the update call's wall time and result.
The assessment sequence links the native output to the global damage decision,
including forced redraw, wallpaper, input, shell and output changes. The log
distinguishes input damage, target damage and the acquired image's repaint
scope. A full pixel count can also come from a set of rectangles.

For lightweight hardware measurements, enable `tessera::scanout=trace` alone
on the compositor. It records the accepted feedback ID, sequence, timestamp
and output frame, the Wayland surface ID and whether it is the shell panel.
Surface and feedback IDs are local to each Wayland client. Each CRTC records
its kernel flips. When the vblank sequence advances by two or more, a `gap`
record includes the KMS commit start and the input fence signal time when
available. On a composited primary this fence covers the output render.
An overlay-only commit reports the overlay fence. Independent overlay fences
in a combined commit can have different deadlines. Idle periods can also
span multiple vblanks. Interpret a gap against the application's expected cadence.

`tessera::scanout=trace` alone retains the submitted fence until the flip
and only queries it on output gaps. Both this mode and its combination
with `tessera::app_frame=trace` issue no GPU timestamp queries. The CPU and
GPU trace targets provide the individual recording and rendering stages.
On sampled flips, `render_ready_status` gives the result. `no_fence` means
there was no descriptor to inspect. `pending`, `fence_error(code)` and
`ioctl_error(errno)` distinguish an unsignaled fence, a failed fence and a
failed query. An empty sync file, more than eight component fences, or a
missing component timestamp also gets a distinct status. A merged fence is
reported as `signaled` with the last component timestamp only when all
components have a successful, timestamped signal.

Start an Optics client with `OPTICS_TRACE_PACE=1` and
`OPTICS_TRACE_PACE_FILE` set to a new file. Close its window normally to
export the client rings, and inspect the compositor's JSON `tessera::app_frame`
and `tessera::scanout` logs together with the client trace on the same
`CLOCK_MONOTONIC` clock. Feedback follows the existing visibility and sampling
policy, including the whole-scene fallback when overview thumbnails cannot be
enumerated.

- `surface_commit_ns` marks Wayland dispatch. `promote_ns` marks when a
  staged buffer became eligible for sampling. `acquire_hold_ns` is its
  time in the acquire queue, including time until the compositor observes readiness.
  The four client columns `client_acquire_ns`, `client_record_ns`,
  `client_submit_ns` and `client_present_ns` measure elapsed calls,
  including waits. Their sum is `client_cpu_ns`. When available,
  `client_host_record_ns` measures the application's display-list recording
  for the same frame. It runs on the UI thread before handoff on the threaded
  backend and is part of `client_record_ns` on the single-thread backend.
  `client_present_result` gives the Optics return code (zero means success).
  If several attempts used one pulse, `client_present_attempts` gives their
  count. Stage columns are empty when the successful attempt is ambiguous.
- On traced DRM render targets, `record_start_mono_us` follows target
  acquisition. `submit_return_mono_us - frame_submit_cpu_us` estimates
  entry to the compositor's `frame.submit()`. `record_to_submit_us`
  measures elapsed time between these two points in the same frame.
  `gpu_ms` measures the GPU's recorded command range separately.
- `commit_mono_us` marks entry to the atomic commit, and
  `render_ready_mono_us` marks the submitted input fence's last signal.
  The CSV labels flips with unsampled fence timing
  `not_recorded`. A legacy explicit `None` with no recorded reason is
  `unavailable`. Both leave the numeric field empty.
  Compare the kernel's `flip_time_us` to application or compositor
  monotonic times only when `commit_mono_us` is present.
- `output_interval_us` is the interval since the last observed flip of
  that CRTC. `surface_flip_interval_us` is the interval between flips
  traced to feedback for this surface on that CRTC. A different window
  can keep the output flipping while this surface repeats its content.
  Evaluate intervals during continuous updates and account for client
  idling, omitted feedback requests and trace boundaries.

The [window update pacing triage guide](investigations/window-update-pacing.md)
documents both signatures, the attribution table, and the verified 120 Hz VT2
baseline.
