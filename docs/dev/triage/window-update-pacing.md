# Window Update Pacing Triage

Diagnostic guide for attributing tail-latency frame drops on a visible window
between the application, `tessera-wayland`, `tessera`, `tessera-shell`,
`tessera-platform`, and `optics` (see
[Observability](../observability.md#following-one-applications-frame-to-scanout)
and [Root test suites](../../../tests/README.md#window-update-pacing)).

## Invariants

1. **Per-window scanout cadence, not just output flip cadence.** An output can
   flip at 120 Hz because another surface (such as the dock or a background
   animation) is updating while the foreground window repeats its previous
   buffer for two or more refresh periods. Always measure `surface_flip_interval_us`
   and per-serial kernel vblank deltas on the target window's CRTC.
2. **Pre-warmed output slots and off-frame asset preparation.** First-use
   Vulkan working-attachment allocations and decoded wallpaper uploads must not
   execute inline on the compositor frame thread during a live window commit
   ([ADR-0293](../../adr/0293-wallpaper-preparation-outside-the-frame-loop.md)).
   Output swapchain slots are pre-warmed before the first client frame; static
   wallpapers are populated into linear DMA-BUF memory on a worker thread so
   frame-thread activation takes tens of microseconds.
3. **Localized damage without bounding-box overdraw.** Separated dirty regions
   (for example, a centered application window and a bottom dock) must not
   trigger full-screen clears, full-screen wallpaper shading across the
   untouched gap, or full-screen panel backing allocations:
   - `tessera-shell` crops its panel swapchain to tile-aligned painted bounds
     (`PanelGeometry`) and reports `paint_bounds` over `tessera_shell_v1`.
   - `optics_gfx` (`libs/gfx/src/canvas/backend_vk.c`) resolves pairwise-disjoint
     `pass_areas` once at pass begin, clears only those disjoint rectangles via
     `vkCmdClearAttachments` when a gap exists, replays root-pass draws that
     straddle multiple disjoint regions per intersecting rectangle, and derives
     `renderArea` directly from `pass_areas` so capacity degradation remains
     consistent across clear, draw, and output encode.
4. **No spurious full-screen repaints on unrelated configuration reloads.**
   Re-applying identical output policies must not bump `outputs_revision`, and
   reloading non-visual configuration (such as `[wallpaper]` before the new
   asset finishes preparing) must not set `chrome_dirty`.
5. **No bufferless-callback stall on motion onset.** In `optics_window`'s
   display pacer, a pending `wl_surface.frame` callback from a commit that did
   not attach a new buffer must be replaceable when a real draw is requested;
   pending callbacks attached to real buffers remain paced.

## Fast diagnostic recipe

### 1. Reproduce off-screen first (CI / private Wayland socket)

Verify protocol ordering, pixel visibility, buffer reuse, and offline physical
replay without taking a VT:

```bash
cargo test -p tessera-tests --no-default-features --features window-pacing --test e2e reference_window_pace::
python3 -B -m unittest discover -s scripts -p test_window_pace.py
python3 -B scripts/run-reference-window-pace.py --replay tests/fixtures/window-pace-campaign
python3 -B scripts/run-reference-window-pace.py --replay tests/fixtures/window-pace-submit-gap
```

For Optics client motion-onset verification over a private socket:

```bash
TESSERA_PACE_REQUIRE_EVERY_SLOT=1 ./scripts/with-optics.sh cargo test --locked -p tessera-tests \
  --no-default-features --features optics-window-pacing --test e2e window_pace:: \
  -- --include-ignored --nocapture --test-threads=1
```

### 2. Capture physical scanout on a spare VT (DRM/KMS)

Build `release-fast` binaries on the graphical session, then capture a short
isolated DRM session on a logged-in spare VT (for example, `tty2`). The runner
switches VTs, runs cold first-window, warm second-window, live wallpaper swap,
and a 25 ms positive delay control, restores the original VT, and evaluates the
raw evidence offline:

```bash
export TESSERA_DEV_PROFILE=release-fast
./scripts/run-drm-session.sh --build-only
cargo build --locked -p tessera-tests --no-default-features --features window-pacing --profile "$TESSERA_DEV_PROFILE" --bin tessera-window-pace
capture=$(mktemp -d)/vt2
python3 -B scripts/run-reference-window-pace.py \
  --capture-dir "$capture" --connector eDP-1 --refresh-mhz 120000 \
  --frames 241 --runs 2 --detail --control \
  --wallpaper assets/wallpapers/parallax-alpine/far.png \
  --reload-wallpaper assets/wallpapers/procedural-generation.png
```

The runner checks the session build record before switching VTs. Pass
`--bin-dir` only to measure an independently prepared build.

Pass `--detail` to add `tessera::cpu_frame`, `tessera::gpu_frame`,
`tessera::shell_frame`, and wallpaper loader traces; omit `--detail` for
lightweight baseline runs. Exit `0` means zero natural missed vblanks and an
accurately detected delay control; exit `1` reports a measured regression; exit
`2` reports missing or inconsistent evidence (including missing `frame-stats`
agreement or missing `shell_stage_records` in `--detail` mode).

### 3. Attribute a gap from the report

Every physical gap in `analyze-window-pace.py` places client commit, server
commit, recording start, `frame.submit()` return, KMS atomic commit, and input
fence signal (`render_ready`) on one monotonic clock relative to the previous
physical flip (`from_previous_flip_us`):

| Observation on the missed frame | Responsible layer | First place to inspect |
|---|---|---|
| `client_commit` arrives after the previous flip's latch deadline | Application / toolkit pacer | Client `OPTICS_TRACE_PACE` (`check-window-pace.py`), `display_pacer.c` |
| `acquire_hold_ns` spans a refresh period (`acquire_ready=false`) | Client GPU queue / explicit sync | Client render workload or fence export (`wp_linux_drm_syncobj_v1`) |
| `record_start` is late relative to `previous_flip_dispatch` | Compositor frame thread before render | `wallpaper_activations`, `cpu_queries_us`, `cpu_scene_us`, `damage_causes` |
| `record_to_submit_us` or `frame_submit_cpu_us` exceeds budget | Compositor recording / Vulkan submit / kernel `EXECBUFFER2` | Output slot warmup, first-use BO allocation, `shell_overlap` |
| `gpu_ms` high with `repaint_px` small and `repaint_bbox_px >> repaint_px` | Disjoint-damage clear or draw overdraw | `optics` `backend_vk.c` `pass_areas` clear and draw scissor replay |
| `gpu_ms` high with `damage_px == output_px` and unexpected `damage_causes` | Spurious full-screen damage | `damage.rs`, `settings.rs` (`chrome_dirty`), `window_manager.rs` (`outputs_revision`) |
| `render_ready` signaled well before vblank, yet kernel flipped one slot late | Display engine / KMS latch deadline | Driver / kernel trace for the same CRTC and `flip_sequence` |

## Resolved root causes

All defects below were reproduced on an Intel Arrow Lake 3072×1920 @ 120 Hz
(`eDP-1`, 8.333 ms period) panel and verified by controlled before/after VT2
captures and automated regressions:

1. **Unbounded per-frame Vulkan secondary command buffers (`optics`).**
   Deferred canvas effects allocated new secondary command buffers every frame
   (~240/s, ~528 MiB/32 s anonymous growth), causing 25–50 ms recording stalls
   on large windows. Fixed by reusing per-slot command buffers (steady 6
   buffers; clear calls dropped from >20 ms to <0.5 ms).
2. **Wayland presentation feedback sequence and stale-buffer bugs (`tessera-wayland`).**
   Fixed swapped high/low 32-bit `wp_presentation_feedback.presented` sequence
   halves and ensured superseded buffers discard pending feedback rather than
   attributing a later flip to a replaced buffer.
3. **First-use output attachment stalls on cold start (`tessera`).**
   First use of the 47 MB linear working attachment blocked i915 `EXECBUFFER2`
   for ~9.8 ms on frame 2. Fixed by pre-warming all three output slots before
   the first client frame and uploading cached small SHM updates while waiting
   for the previous flip.
4. **Frame-thread wallpaper upload stalls (`tessera-wallpaper`, `tessera-platform`).**
   Activating a decoded 4K wallpaper on the frame thread took ~17.3 ms (and
   moving only texture creation to a worker still left an 8.3 ms first-use
   kernel submit stall). Fixed by populating a linear DMA-BUF on the worker
   thread (`sampled_pixels.rs`) with explicit CPU write sync before import;
   live 4K swaps now run ~8.3–8.9 ms on the worker and ~10–16 µs on the frame
   thread.
5. **Full-screen panel allocation and over-broad repaint regions (`tessera-shell`, `tessera-shell-client`, `tessera`).**
   The initial 268×131 logical-pixel dock allocated a 47 MB (3072×1920)
   backing swapchain and triggered full-screen repaints on startup. Fixed by
   cropping panel swapchains to tile-aligned painted bounds (720×480 for the
   idle dock), carrying `paint_bounds` and `buffer_rect` on `tessera_shell_v1`,
   and scoping isolated window and panel updates to painted footprints.
6. **Disjoint-damage bounding-box clear and wallpaper overdraw (`optics`).**
   When a centered window and bottom dock updated together (`repaint_px`
   90K–458K px), their union bounding box reached 2.48M–3.46M px.
   `backend_vk.c` ran `LOAD_OP_CLEAR` and full-screen wallpaper shading over
   the entire bounding box, driving `gpu_ms` from 0.10–0.48 ms up to
   1.8–6.365 ms (causing a 16.670 ms miss even with external driver probes
   disabled). Fixed by clearing only disjoint `pass_areas` via
   `vkCmdClearAttachments`, replaying straddling root-pass draws per
   intersecting disjoint rectangle, and deriving `renderArea` from `pass_areas`.
   Disjoint-damage `gpu_ms` dropped to 0.7–1.64 ms across 3.46M px bounding
   boxes (>6.6 ms headroom at 120 Hz).
7. **Spurious full-screen repaint bursts on wallpaper config reload (`tessera-wayland`, `tessera`).**
   `set_output_policies` lacked an equality guard (bumping `outputs_revision`
   and re-broadcasting output globals on every reload) and
   `install_configuration` unconditionally set `chrome_dirty = true`, producing
   an unnecessary 3-frame full-screen repaint burst before the new wallpaper
   even finished decoding. Fixed by guarding both with exact equality diffs.
8. **Bufferless frame-callback stall on motion onset (`optics`).**
   `display_pacer.c` blocked a new draw behind an outstanding callback-only
   Wayland commit, delaying the first motion frame by one refresh period
   (239/240). Fixed by allowing real draws to supersede bufferless pending
   grants (verified 240/240 in `window_pace::`).

## Verified baseline

On the fixed 120 Hz `eDP-1` reference panel (Tessera `release-fast` + local
Optics `0.0.105`):

| Acceptance run (240 intervals per window) | Cold first window max | Warm second window max | Live wallpaper swap max | Natural missed slots | 25 ms injected control | Max disjoint `gpu_ms` |
|---|---:|---:|---:|---:|---|---:|
| `accept-far-detail` (small → 4K, `--detail`) | 8.337 ms | 8.337 ms | 8.338 ms | 0 | 25.004 ms (caught) | 1.715 ms |
| `accept-4k-detail` (4K → small, `--detail`) | 8.338 ms | 8.337 ms | 8.337 ms | 0 | 24.998 ms (caught) | 1.636 ms |
| `accept-far-light` (small → 4K, lightweight) | 8.338 ms | 8.338 ms | 8.338 ms | 0 | 25.000 ms (caught) | — |
| `accept-4k-light` (4K → small, lightweight) | 8.337 ms | 8.337 ms | 8.337 ms | 0 | 25.003 ms (caught) | — |
| `audit-reload-verify-2` (4K → small, post config-reload fix) | 8.337 ms | 8.337 ms | 8.337 ms | 0 | 24.999 ms (caught) | 1.64 ms (single 3-slot reload burst) |

Across all five independent cold launches (**3,600 natural window-update
intervals**), zero refresh slots were missed (`max <= 8.338 ms`), and all five
25 ms delay controls were caught on the exact injected serial. The repository
retains a compact passing v2 capture (`tests/fixtures/window-pace-campaign`)
and a real submission-gap regression (`tests/fixtures/window-pace-submit-gap`)
for offline CI replay.

## Anti-regression guardrails

Preventing future long-tail regressions relies on four automated boundaries
rather than post-hoc triage:

1. **Pre-drop frame-budget gates (`scripts/analyze-window-pace.py`, `scripts/run-reference-window-pace.py`).**
   Every `--detail` campaign (live capture and offline `--replay`) automatically
   enforces refresh-proportional budgets alongside zero missed vblanks:
   - `gpu_p99_ms <= 50%` of the refresh period (4.167 ms at 120 Hz)
   - `gpu_max_ms <= 75%` of the refresh period (6.250 ms at 120 Hz)
   - `cpu_max_us <= 40%` of the refresh period (3,333 µs at 120 Hz)
   - Zero unexpected full-output repaints (`full_repaint_frames == 0`) and
     partial-damage pixel ceiling (`repaint_max_px <= 25%` of `output_px`) on
     steady-state window runs
   - Zero spurious `chrome_dirty` or `outputs` damage causes across all runs
     (including live wallpaper config reloads), plus zero `forced` full redraws
     on steady-state runs
2. **Universal Chrome idle and convergence contract (`crates/tessera-shell/src/tests.rs`).**
   `idle_default_chrome_stays_quiescent_across_frames` and
   `every_transient_chrome_converges_to_zero_composition_and_idle` exercise
   every registered `Chrome` component through activation and dismissal/expiry,
   requiring convergence within bounded frames to `!anim_pending()`,
   `!damage_pending()`, `!requires_composition()`, `next_animation_deadline().is_none()`,
   and an empty `input_region`.
3. **Separated compositor damage vs. output-policy invalidation (`crates/tessera/src/runtime/`).**
   `DamageTracking` keeps `output_policy_dirty` independent of `chrome_dirty`,
   and `CompositorRuntime::mark_compositor_chrome_dirty()` only flags full
   chrome damage when compositor-owned chrome actually composes pixels
   (out-of-process `tessera-shell` panels carry their own Wayland surface
   damage). `classify_config_reload` isolates wallpaper-only reloads from
   display, layout, and chrome invalidation.
4. **Dual-repo real-GPU partial-damage suites.**
   Optics `test_partial_paint.c` (under `VK_LAYER_KHRONOS_validation`) and
   Tessera `disjoint_damage_updates_both_regions_and_preserves_untouched_gap`
   pin per-area clear and straddling-draw replay on real Vulkan hardware.

## Scope and non-workarounds

- **Confirmed boundaries.** The verified baseline covers fixed 120 Hz single
  output, small-region SHM updates, static image wallpaper swaps, and cropped
  dock updates on Intel i915/ANV. Video or 3D wallpapers, VRR, multi-output
  mirrored/extended topologies, GPU-saturated 3D games, and other GPUs/drivers
  require their own dedicated measurements.
- **Do not paper over client bugs.** If `from_previous_flip_us.client_commit`
  or `acquire_hold_ns` shows the application submitted late or withheld its own
  animation, attribute the stall to the client rather than relaxing compositor
  pacing or bypassing explicit sync.
- **Third-party / Optics live traces.** For non-reference Optics applications,
  collect live datagrams with `../optics/tools/probes/capture_wayland_pace.py`
  and run `scripts/check-window-pace.py` against the compositor's
  `tessera::scanout` and `tessera::shell_frame` logs.
