# Overview verification

[ADR-0322](../../../adr/0322-overview-layout-lifetime.md) defines the layout and
rendering invariants. Use the ordinary desktop automation suite for pixel
correctness. Use the single ignored profile below for pacing. The driver owns
the isolated compositor, the scene client owns pixels and commits, and
[vista_pacing.py](../../../../scripts/vista_pacing.py) interprets traces
offline. The profile never switches VTs.

## Prepare on the desktop

Run from the checkout root with the matching Optics build. Build the session
and test executable before switching seats. The scene executable is built
alongside the test and selected by Cargo.

```bash
set -o pipefail
cargo build --locked --profile release-fast -p tessera -p tessera-shell-client -p tessera-idle -p tessera-settings
export TESSERA_TARGET_DIR="$PWD/target/release-fast"
cargo test --locked -p tessera-tests --test e2e -- desktop_automation:: reference_window_pace:: --test-threads=1
profile_bin=$(cargo test --locked -p tessera-tests --test e2e --no-run --message-format=json |
  python3 -c 'import json,sys
print(next(m["executable"] for m in map(json.loads, sys.stdin) if m.get("executable") and m["target"]["name"] == "e2e"))')
printf '%s\n' "$profile_bin"
```

Use the printed absolute path in the test login. Keep its companion binaries
in place. Avoid rebuilding or changing shared libraries during a run.

## Run one workload per process

```bash
export TESSERA_TARGET_DIR="$PWD/target/release-fast"
export TESSERA_AUTOMATION_TRACE_DIR="$(mktemp -d)"
export TESSERA_PROFILE_CLIENTS=6 TESSERA_PROFILE_ACTIVE=6
export TESSERA_AUTOMATION_BACKEND=headless
case_name=desktop_automation::overview_profile::overview_frame_profile
"$profile_bin" --list --ignored --exact "$case_name" | grep -Fx "$case_name: test" &&
  chrt -o 0 "$profile_bin" --exact "$case_name" --ignored --nocapture --test-threads=1
```

Choose the backend before running the final command. Check that exactly one
test ran. Each run reports the actual output mode, client commit rates, CPU
budget misses and rolling percentiles. The raw log includes setup. Analyze
the printed **.sample** file, which starts after four warm-up toggles and
belongs to the child in nested tests. Keep a new trace directory per run.
Omit the trace variable for an uninstrumented control.

| Backend | Purpose | Required setup |
| --- | --- | --- |
| `headless` | CPU and GPU work without a host | 3072 × 1920 at 120 Hz, 2× |
| `nested-private` | Repeatable Wayland callbacks | Private headless parent |
| `nested` | Host callback behavior | Absolute host `WAYLAND_DISPLAY` socket path |
| `drm` | Kernel flip cadence | Active local text login, single output, `TESSERA_PROFILE_CONNECTOR` set to the actual connector |

For DRM, follow [VT isolation and recovery](automated-isolated-vt-drm.md).
Use a spare logged-in VT. Keep the original session alive and restore it
after the run. Before recording pacing or benchmark numbers, stop or pause
heavy GPU workloads on the original VT (games, hardware video decode, offline
renders, local AI/compute): switching VTs transfers DRM master only and does
not free VRAM or halt `/dev/dri/renderD*` queues. The driver verifies the
active local login, creates a private session bus and requests 2× scale with
VRR off. Verify the reported mode. Use `TESSERA_PROFILE_DETAIL=1` with
tracing for a separate diagnostic pass.
The lightweight DRM pass records CPU and scanout. Detailed runs add fence,
iteration and GPU queries and can perturb timing.

| Clients | Active | Question |
| --- | --- | --- |
| 6 | 6 | Does the whole pipeline work with ordinary load? |
| 33 | 0 | What does motion cost with settled textures beyond the former cutoff? |
| 64 | 0, 32, 64 in separate runs | How does full-frame streaming change the dense workload? |

Each mapped client commits one complete 320 × 240 XRGB image. Active clients
then change the whole image at a target of 60 Hz. A zero count leaves every
window static. The driver reads the commit counters after warm-up without
restarting the producers. It subtracts those baselines from the counts at
idle. A run fails if an active client made no progress during sampling.
Rates are estimates over the controller interval. Socket round trips can
skew the boundaries slightly. A commit can be superseded before a flip.
This synthetic
load excludes video decoding. The private overlap regression alone uses a
single centered patch to test partial damage. Retire old corner-marker
results from full-frame comparisons.

Transitions toggle every 280 ms. The test requires at least 320 new frames,
a fresh rolling window and the requested duration.
Use `TESSERA_PROFILE_SECONDS` for sustained runs. Compare changes in A/B/B/A
order with the same hardware, workload and tracing. Report each run and
sample count separately.

## Read the matching sample

Set `sample` to the printed path. A versioned JSON header in the sample
records backend, connector, actual mode and scale, trace detail, client
counts, per-producer commit deltas, elapsed time, toggle count, CPU
budget counters and an optional `provenance` block (Tessera and Optics
revisions, dirty-worktree SHA-256 fingerprint, kernel release, CPU model,
DRM kernel drivers and Vulkan driver summary). The analyzer returns these
under `profile` and rejects a mismatched source, malformed provenance or
multiple headers. Plain compositor logs and older samples lack this field.

The ordinary `desktop_automation::` suite includes
`overview_resource_lifecycle_and_mid_upload_exit_recovery`, which runs a
fixed headless `1200x800@60` workload of six 320 × 240 full-frame SHM
clients (> 256 KiB, triggering `UploadBuffer` promotion) across one warm-up
and five churn rounds with overview toggles and mid-upload client `SIGKILL`.
After each idle-settled round it checks zero growth across persistent FD
categories, bounded total FDs and `VmRSS`, and verifies fresh clients map
and stream cleanly afterwards.

The header describes the entire post-warm-up run. The interval analysis
filters to consecutive moving frames. A render report with `--last` further
limits intervals without changing the header counters.

```bash
python3 scripts/vista_pacing.py "$sample" --backend headless
python3 scripts/vista_pacing.py "$sample" --backend nested
python3 scripts/vista_pacing.py "$sample" "$TESSERA_PROFILE_CONNECTOR"
python3 scripts/vista_pacing.py "$sample" "$TESSERA_PROFILE_CONNECTOR" --require-completion --require-iterations --require-gpu --require-uploads
```

Choose one command in order for headless, either nested backend, lightweight
DRM or detailed DRM. Inspect missing and unmatched observations before
drawing conclusions. See the [trace reference](../../internals/investigations/overview-pacing.md)
for timing definitions, optional host correlation and GT sampling.

## Lessons from the December 2026 runs

- Layout and input must consume the same snapshot. Verify workspace stacking
  and main preview separation independently, including fractional scale.
- Static, partial and full updates exercise different paths. The earlier
  corner marker changed 1,024 of 76,800 pixels. It could test damage
  tracking but understated the workload of full-window updates by design.
- In one 6-client diagnostic run on 17 December at 3072 × 1920 and 120 Hz,
  all clients submitted about 59.8 frames/s. CPU processing missed 0 of 320
  budgets. Kernel flips crossed a refresh boundary in 13 of 213 consecutive
  moving intervals. A second run with a private session bus recorded 0 of
  320 CPU misses and 29 of 220 multi-cycle intervals, with 30 intervening
  vblanks. The denominators cover different events. These runs validate the
  measurement path and do not isolate the effect of the session bus.
- In two earlier 64-client full-update runs after caption reuse, 277 of 278
  moving intervals spanned multiple cycles. For 274 of those gaps the GPU
  fence came after KMS return and completion reached or exceeded the next
  estimated boundary. Lower caption CPU time did not establish smoother
  presentation. These observations describe specific runs, not release gates.
- Keep unsuccessful layer-isolation experiments out of acceptance builds.
  Upload, recording and drawing can overlap. Do not sum percentiles, infer
  a hardware limit from one run or keep a GT sampler polling to raise clocks.

### What the six native traces establish

Replaying the two 6-window traces and four 64-window caption comparisons
on 17 December produced the following results for consecutive moving
intervals. All runs used the internal 3072 × 1920 output at 120 Hz and
full-window SHM producers. The 64-window runs used the earlier controller.
Keep their timing distributions separate from the new profile.

| Workload | Intervals by run | Full repaints | Newly expanded to full at target or repair |
| --- | --- | --- | --- |
| 6 windows | 213, 220 | 433/433 | 0 |
| 64 windows | 148, 147, 131, 137 | 563/563 | 0 |

All 996 intervals had both CPU scope and GPU area metadata. Full damage
was already present at the input to target composition on timely and late
frames. This rules out an increase in repaint extent at image acquisition
as the distinguishing factor in these runs. It leaves the cost of full
composition, uploads, scheduling and GPU execution open. It says nothing
about stationary overview frames, which the transition filter excludes.

## Physical interaction

For native acceptance, use the matching build in a dedicated DRM session,
verify the active mode with `tessera display list`, then monitor
`tessera system frame-stats --watch 500`. With six clients, perform slow
swipes, pause midway, reverse before release and cancel in both directions.
Check that a stationary finger stops travel, cancellation returns to the
origin, captions remain attached, and closing a client preserves the next
target. Repeat with reduced motion. Compare misses over the interaction
interval and inspect flip intervals separately from CPU frame durations.
