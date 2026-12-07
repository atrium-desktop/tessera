[How-to Guides](index.md) > Validate KMS Overlay Offload

---

# How to Validate KMS Overlay Offload

This is the hardware validation procedure for the one-candidate overlay path
from
[ADR-0235](../adr/0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md).
It validates real DRM/KMS behavior that unit, integration, and nested tests
cannot prove.

As of [ADR-0291](../adr/0291-unified-per-output-plane-assignment-and-default-bypass.md),
direct scanout, overlay offload, and video underlay are all enabled by default
under `TESSERA_PRESENTATION_MODE=auto`. Set `TESSERA_PRESENTATION_MODE=composite`
to disable hardware plane bypasses for A/B comparison.

Automated coverage before this hardware layer:

- **Unit/property**: `crates/tessera-composite/src/presentation/overlay.rs`
  covers candidate policy, rejection ordering, placement identity, and the
  Primary-repaint contract ([ADR-0236](../adr/0236-overlay-placement-is-a-pure-state-machine.md)).
- **Backend unit**: `crates/tessera-platform/src/drm.rs` covers the pure
  overlay request values (source/destination 16.16 geometry, alpha, zpos,
  fence, damage support) without a DRM card.
- **Integration**: `tests/integration/composite_overlay.rs`
  exercises accepted-plan -> placement -> buffer update -> movement ->
  deactivation through the public presentation boundary.
- **Protocol E2E**: the existing `*_e2e` tests cover real clients against the
  real Wayland server, but not KMS scanout.

This runbook is the manual **KMS system test** layer. It is not a substitute
for a future automated HIL runner; it is the acceptance procedure until that
runner exists.

## What This Test Proves

- The candidate policy accepts only a topmost, single-surface, opaque,
  identity-mapped dma-buf window.
- The backend can import the candidate and validate Primary + Cursor + Overlay
  as one atomic `TEST_ONLY` request.
- The real commit scans out Primary + Cursor + Overlay together and retires the
  overlay client buffer with the page flip.
- Chrome, overview, switcher, capture, lock, VT switch, and hotplug correctly
  deactivate overlay and repaint Primary.
- Failure falls back to composition without leaving a hole or a stale client
  buffer.

It does **not** prove the final performance shape: the first path still
submits Primary alongside overlay content updates. Overlay-only commits are a
follow-up optimization.

## Prerequisites

- A seat manager (`seatd` or `logind`) and a user in the `seat` group.
- A free VT and, ideally, a second VT or SSH session for recovery.
- The repository checked out at the revision under test.
- Build the binary **before** switching VTs.
- Never run the DRM backend as root.

On a multi-GPU machine, identify the card that owns the display connectors and
set `TESSERA_DRM_DEVICE` explicitly.

## Build

From the graphical session:

```bash
cd "$(git rev-parse --show-toplevel)"
cargo build --profile release-fast -p tessera
```

## Persistent Evidence

Write logs under the user state directory, not `/tmp`, so they survive a
reboot and can be read from the graphical session or another getty:

```bash
LOG_DIR=${XDG_STATE_HOME:-$HOME/.local/state}/tessera/kms-system-test
mkdir -p "$LOG_DIR"
```

Use a timestamped file for each run:

```bash
LOG="$LOG_DIR/overlay-enabled-$(date +%Y%m%d-%H%M%S).log"
```

## Baseline Run (Overlay Disabled)

Use this only when you need to separate a normal DRM failure from an overlay
failure. Switch to a free VT (`Ctrl+Alt+F3`), log in as the seat user, and run:

```bash
cd "$(git rev-parse --show-toplevel)"
LOG_DIR=${XDG_STATE_HOME:-$HOME/.local/state}/tessera/kms-system-test
mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/baseline-$(date +%Y%m%d-%H%M%S).log"

TESSERA_BACKEND=drm \
RUST_LOG='info,tessera_platform::drm=debug' \
target/release-fast/tessera 2>&1 | tee "$LOG"
```

Confirm the normal desktop works before enabling overlay:

- outputs light up at the expected mode;
- pointer, keyboard, focus, and window movement work;
- direct scanout still logs `direct scanout active` for an eligible full-output
  client;
- no repeated atomic-commit or page-flip errors.

Do not continue if the baseline fails.

## Audit Run (No Allocation)

Use this only when the overlay system test does not activate overlay and you
need to see why. It exercises candidate gathering, rejection telemetry, and the
complete-set `TEST_ONLY` probe. It never allocates or presents an overlay.

```bash
cd "$(git rev-parse --show-toplevel)"
LOG_DIR=${XDG_STATE_HOME:-$HOME/.local/state}/tessera/kms-system-test
mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/audit-$(date +%Y%m%d-%H%M%S).log"

TESSERA_BACKEND=drm \
RUST_LOG='info,tessera::runtime::scanout=debug,tessera::runtime::presentation=debug,tessera_platform::drm=debug,tessera_composite::presentation::overlay=debug' \
target/release-fast/tessera 2>&1 | tee "$LOG"
```

Inspect the audit:

```bash
grep -nE 'plane allocation|overlay candidate|overlay offload|overlay TEST_ONLY|kms-rejected' "$LOG"
```

Expected startup line:

```text
drm: plane allocation: N primary assigned, N cursor assigned, N overlay available
```

If no overlay candidate is ever accepted, the rejection labels in
[Failure Triage](#failure-triage) explain why.

## Enabled Run

```bash
cd "$(git rev-parse --show-toplevel)"
LOG_DIR=${XDG_STATE_HOME:-$HOME/.local/state}/tessera/kms-system-test
mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/overlay-enabled-$(date +%Y%m%d-%H%M%S).log"

TESSERA_OVERLAY_OFFLOAD=1 \
TESSERA_BACKEND=drm \
RUST_LOG='info,tessera::runtime::scanout=debug,tessera::runtime::presentation=debug,tessera_platform::drm=debug,tessera_composite::presentation::overlay=debug' \
target/release-fast/tessera 2>&1 | tee "$LOG"
```

Multi-GPU:

```bash
TESSERA_OVERLAY_OFFLOAD=1 \
TESSERA_DRM_DEVICE=/dev/dri/card1 \
TESSERA_BACKEND=drm \
RUST_LOG='info,tessera::runtime::scanout=debug,tessera::runtime::presentation=debug,tessera_platform::drm=debug,tessera_composite::presentation::overlay=debug' \
target/release-fast/tessera 2>&1 | tee "$LOG"
```

Inspect the enabled run:

```bash
grep -nE 'overlay offload enabled|plane allocation|overlay offload active|overlay offload inactive|overlay TEST_ONLY rejected|overlay presentation rejected|kms-rejected' "$LOG"
```

Expected activation:

```text
drm: overlay offload enabled for hardware validation (complete-set TEST_ONLY still required)
drm: plane allocation: ...
... overlay offload active for window ...
```

Expected deactivation/fallback:

```text
... overlay offload inactive; compositing
... overlay TEST_ONLY rejected ...
... overlay offload blocked (kms-rejected) ...
... overlay presentation rejected; falling back to composition
```

## Candidate Setup

The policy accepts one topmost, single-surface, opaque dma-buf toplevel whose
buffer mapping a plane can express: a normal transform, optionally cropped or
scaled through `wp_viewport` or a buffer size different from the window
(ADR-0270). Floating windows qualify: their compositor shadow stays in
Primary around the overlay plane (ADR-0269). It rejects windows with
transitions, attention feedback, or a modal dim, and any window overlapped by
chrome, a software cursor, IME popup, drag icon, or client cursor surface.

The simplest trigger is **an opaque floating video window on top of a normal
window**. Launch the clients below and raise the video window. To also cover
the tiled path, set `~/.config/tessera/config.toml`:

```toml
[layout]
default_tiled = true

[[window_rule]]
app_id = "mpv"
role = "tiled"
```

If `[layout]` or `[[window_rule]]` already exists, merge the keys instead of
duplicating the table.

Launch a terminal and a video client:

```bash
foot &
mpv --no-config --wayland-app-id=mpv --vo=gpu --gpu-context=wayland /path/to/video.mkv &
```

Focus the video window so it is the topmost tiled window. A fullscreen client
usually selects direct scanout instead; that is intentional and does not
exercise overlay.

Alternative single-surface dma-buf clients such as `weston-simple-egl` or
`vkcube-wayland` also work if they do not create subsurfaces or CSD.

## Verification Matrix

| Scenario | Action | Expected |
| --- | --- | --- |
| Activation | Two tiled windows, focus the opaque video window | `overlay offload active for window ...` |
| Floating with shadow | Float the opaque video window above another window and focus it | `overlay offload active for window ...`; the shadow around the video looks the same as in the disabled baseline |
| Scaled video | Set the output to a fractional scale (for example 1.25) and repeat Activation. The client's buffer then differs from the physical target, so the plane scales | Either `overlay offload active for window ...` with geometry matching the disabled baseline and no edge artifacts, or one `kms-rejected` followed by stable composition; never repeated activation and fallback |
| Cropped or viewport-scaled video | Use a single-surface dma-buf client that sets a `wp_viewport` source or destination (not `mpv --vo=dmabuf-wayland`, which uses a subsurface and is rejected as `not-single-surface`) | Only the viewport source region is shown, at the same position and size as with overlay disabled |
| Focus shadow repaint | With the floating video offloaded, move focus away without covering the video (for example, click the desktop background or a window that does not overlap it), then focus the video again | The video's shadow switches between inactive and active alpha each time; no stale shadow band; overlay placement stays active |
| Direct-scanout precedence | Make the same client fullscreen, hide chrome | `direct scanout active`; no overlay placement or overlay commit |
| Buffer updates | Play, pause, seek, and scrub the video | No flicker, stale bands, or tearing |
| Chrome overlap | `Super+S` (Control Center) | Overlay deactivates; `overlay offload inactive; compositing` |
| Overview | `Super+O` | Overlay deactivates; full scene repaints |
| Window switcher | `Super+Tab` | Overlay deactivates; switcher previews remain complete |
| Screenshot | `tessera display capture /tmp/overlay-active.png` | Capture includes the overlay content; overlay temporarily deactivates |
| Lock/unlock | `Super+L`, then unlock | No stale overlay region; unlock redraws the complete scene |
| VT switch | `Ctrl+Alt+F2`, then back to the tessera VT | Clean resume; at most one skipped frame |
| Hotplug | Unplug and replug the monitor or dock | Topology reprobes; no stale planes or crash |
| Cursor | Move the hardware cursor across the video | Smooth cursor; no overlay/cursor artifacts |
| Window change | Move, resize, close, or until the video window | Overlay deactivates and Primary repaints the old rectangle |
| Focus change | Raise a normal window above the video | Overlay deactivates; no hole under the raised window |

Useful commands:

```bash
tessera display
tessera display capture /tmp/overlay-active.png
```

## Failure Triage

Candidate policy rejection labels come from
`crates/tessera-composite/src/presentation/overlay.rs`:

| Label | Meaning | Next check |
| --- | --- | --- |
| `session-locked` | Session lock owns the frame | Unlock and retry |
| `capture-pending` | Screenshot/stream/Interaction Domain capture is active | Stop capture and retry |
| `screenshot-freeze` | Freeze session owns the frame | Close the selector/freeze session |
| `surface-transition` | A window/workspace transition is active | Wait for it to settle |
| `overview` / `window-switcher` | A compositor surface owns the scene | Close it |
| `no-candidate` | No eligible toplevel was gathered | Check the window is mapped and visible |
| `candidate-mismatch` | Candidate surface does not belong to the selected window | Report a bug |
| `not-topmost` | Another toplevel is above the candidate | Raise the candidate |
| `not-single-surface` | Subsurface/popup tree present | Use a single-surface client |
| `shm-surface` | Candidate or its tree uses SHM | Use a dma-buf client |
| `client-overlay` | IME, drag icon, or client cursor overlay is visible | Close it |
| `scene-feedback` | Attention pulse, modal dim, or transition | Wait for the transition; dismiss the modal or attention request |
| `not-opaque` | Alpha or incomplete opaque region | Use XRGB or a full opaque region |
| `unsupported-mapping` | Non-normal buffer transform, viewport source outside the buffer, or a surface whose composited rect is not the window rect (for example CSD shadows) | Use a client without buffer rotation or client-side decorations |
| `color-managed` | Plane cannot express the surface color transform | Disable the color-managed path for now |
| `chrome-overlap` | Dock/panel/menu intersects the candidate | Hide chrome or use the work area |
| `software-cursor-overlap` | No hardware cursor plane while cursor is visible | Check cursor-plane allocation |
| `outside-output` | Rectangle is not wholly inside one output | Move the window |
| `no-overlay-plane` | No overlay plane discovered for this CRTC | Inspect the startup plane allocation log |
| `plane-format` | Format/modifier unsupported by the overlay plane | Inspect plane formats/modifiers |
| `kms-rejected` | Complete-set `TEST_ONLY` failed, including plane geometry, scaling ratio, `zpos`, fence, or color constraints. The configuration is remembered and not retried until it changes | Collect the kernel error and plane state; note the buffer and target sizes for scaling refusals |

`overlay presentation rejected; falling back to composition` means the
`TEST_ONLY` or real commit failed after policy acceptance. The runtime disables
overlay and retries a full composited frame. Collect the complete error line.

## Evidence To Collect

For a passing run, keep:

- the persistent log path used for the run
  (default `${XDG_STATE_HOME:-$HOME/.local/state}/tessera/kms-system-test/`);
- `uname -a`;
- `lspci -k | grep -EA3 'VGA|3D'`;
- `tessera display`;
- the candidate client (`mpv`/`weston-simple-egl`/`vkcube-wayland`) and
  whether it used XRGB or ARGB;
- the exact scenarios exercised and their timestamps.

For a failing run, also include:

```bash
LOG=${XDG_STATE_HOME:-$HOME/.local/state}/tessera/kms-system-test/overlay-enabled-<timestamp>.log
grep -nE 'plane allocation|overlay|kms-rejected|TEST_ONLY|drm:' "$LOG"
```

If `drm_info` is installed, include its plane list:

```bash
drm_info > /tmp/drm-info.txt
```

## Exit Criteria

Removing the `TESSERA_OVERLAY_OFFLOAD` gate and enabling overlay offload by
default may happen only after:

- [ ] Activation and deactivation work on at least one real KMS driver.
- [ ] A floating offloaded window keeps a correct shadow, and focus changes
      repaint it without stale bands.
- [ ] Scaled and cropped candidates either scan out with correct geometry or
      are refused once and composite stably; the scaling limits observed per
      driver are recorded.
- [ ] The complete-set `TEST_ONLY` is accepted for the candidate format.
- [ ] Video updates show no flicker, tearing, stale bands, or holes.
- [ ] Chrome, overview, switcher, screenshot, lock, VT switch, and hotplug all
      deactivate and repaint correctly.
- [ ] Cursor motion remains smooth with no overlay/cursor artifacts.
- [ ] Multi-output movement places the overlay on the correct CRTC or falls
      back safely.
- [ ] Buffer release produces no use-after-free, stuck buffers, or frame
      callbacks stalled behind the overlay path.
- [ ] The remaining `kms-rejected` and policy rejection counts are understood
      and documented.

The architecture is already ratified by
[ADR-0235](../adr/0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md);
this runbook is the hardware gate for changing the default policy from
`Disabled` to enabled.

## Video Underlay

Subsurface video underlay (ADR-0277) puts one opaque dma-buf **subsurface**
below Primary and punches a transparent hole in Primary at its z-order, so
browser and player video keeps its controls and subtitles composited above.

It is **enabled by default** alongside direct scanout and overlay offload under
`TESSERA_PRESENTATION_MODE=auto` ([ADR-0291](../adr/0291-unified-per-output-plane-assignment-and-default-bypass.md));
`TESSERA_PRESENTATION_MODE=composite` disables all hardware plane bypasses.

Requirements:

- a Primary plane that lists the alpha twin of the active scanout format
  (`ARGB8888`/`ABGR8888`/`ABGR2101010`/`ARGB2101010`) with the same modifier;
- a `zpos` range that admits an overlay plane strictly below Primary, either
  because Primary's fixed `zpos` is above the overlay's minimum or because
  Primary's writable `zpos` can be raised;
- per-output render targets (not the union-scanout fallback).

The most direct trigger is a video player that renders through a
`wl_subsurface`, which ADR-0235 rejects as `not-single-surface` but underlay
accepts:

```bash
mpv --no-config --vo=dmabuf-wayland --wayland-app-id=mpv /path/to/video.mkv &
```

Inspect:

```bash
grep -nE 'underlay candidate accepted|video underlay unavailable|overlay offload (active|inactive)' "$LOG"
```

| Scenario | Action | Expected |
| --- | --- | --- |
| Activation (fast path) | A browser `<video>` or `mpv --vo=dmabuf-wayland` with `content_type` video | `underlay candidate accepted by policy`; video plays with zero compositor redraws of its region |
| Activation (untagged) | A player that never sets `wp_content_type_v1` | Underlay engages after roughly half a second of steady playback, not on the first frame |
| Controls above the hole | Hover the player to reveal controls/subtitles | Controls and subtitles draw normally over the video; no black band, no clipped video |
| Glass veto | Dock or Control Center overlapping the video | Underlay is refused (`backdrop-overlap`); the video composites normally and the glass shows real content, never black |
| Pause | Pause playback and wait | Underlay disengages after the idle timeout and Primary returns to opaque `XRGB` |
| Resize or move | Drag or resize the video window | Underlay disengages during the change and re-engages only after the geometry settles; no flicker loop |
| Fallback | A driver that refuses the hole-punched set | One `kms-rejected`/`primary-alpha-unsupported`, then stable composition; never repeated attempts |
| Overview / switcher / capture / lock | `Super+O`, `Super+Tab`, `tessera display capture`, `Super+L` | Underlay deactivates and each scene renders the video normally |

Collect `drm_info` plane state (`zpos` ranges, Primary `pixel blend mode`, and
alpha formats) for whatever driver you test.

## Multi-GPU

Multi-GPU (ADR-0276) lights outputs on every KMS card. Verify on a hybrid
laptop plus an external port, and on a dock:

1. **Discovery.** With both cards present, `tessera display` lists outputs from
   every card, each with its `scanout_device` (`dev_id`, `foreign`). A desktop
   whose monitors all hang off the discrete GPU must report the discrete card
   as non-`foreign`; a hybrid laptop with the panel on the iGPU must report the
   iGPU as non-`foreign`.
2. **Render-device choice.** Check the logs: the compositor must pick the card
   driving the internal panel (or `boot_vga`/integrated), so the dGPU can enter
   RTD3 while the desktop is static. Confirm with `cat
   /sys/bus/pci/devices/<dGPU>/power/runtime_status` staying `suspended` at
   idle.
3. **Cross-device presentation.** Move a window onto the foreign output. The
   log reports either `DirectPeerImport` or `LinearStagingCopy` per connector;
   a staging copy logs a warning above 4 ms. Video and scrolling must stay
   smooth, with no tearing and no frame-rate collapse.
4. **Direct scanout on a foreign output.** Run a fullscreen game on the
   discrete-wired monitor with `DRI_PRIME`/`VK_ICD` selecting the discrete GPU.
   Expect `direct scanout active` and no compositor redraw.
5. **Feedback re-targeting.** Drag a window from the iGPU output to the dGPU
   output and back. A client honoring `linux-dmabuf` v4 feedback reallocates for
   the new `target_device`; check that `wayland-info`/client logs show the new
   preferred tranche and that `LinearStagingCopy` stops being needed.
6. **Unplug isolation.** Unplug the dock or the discrete card's output. Only
   that card's outputs disappear; the primary desktop keeps running and no
   atomic-commit errors appear for the surviving card.

## Related Documents

- [Rendering and KMS Plane Reference](../reference/rendering.md)
- [How to Run tessera on Bare Metal](bare-metal-drm.md)
- [ADR-0234: Output layers are plane-allocation contracts](../adr/0234-output-layers-are-plane-allocation-contracts-not-scene-layers.md)
- [ADR-0235: Overlay offload candidate policy](../adr/0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md)
- [ADR-0237: A direct-scanned Primary excludes overlay offload](../adr/0237-a-direct-scanned-primary-excludes-overlay-offload.md)
