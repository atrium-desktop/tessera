# Presentation Roadmap Handoff

Status of the presentation roadmap: windowed overlay offload, content type,
idle inhibition, VRR, output transforms, per-output color, multi-GPU, and
video underlay. It covers what has landed on `dev`, what remains, and how to
continue without breaking the invariants. Written for the next engineer or
agent picking the work up.

Read first: [Architecture](architecture.md), the
[rendering reference](../reference/rendering.md), and the ADRs named below.

## Landed

Every item below has unit and integration coverage. **None has been validated
on real hardware.** That validation is the first remaining task.

| Area | ADR | Commits | What it does |
|------|-----|---------|--------------|
| Floating-window overlay | [0269](../adr/0269-compositor-outer-shadows-stay-in-primary-under-overlay-offload.md) | `77d91486` | Compositor shadows are not scene feedback; Primary keeps the offloaded window's shadow; activation changes damage Primary |
| Scaled/cropped overlay | [0270](../adr/0270-scaled-and-cropped-overlay-candidates-and-kernel-rejection-memo.md) | `396a20d4`, `c553421a` | `ScanoutSource` 16.16 SRC from viewport; `TEST_ONLY` proves scaling; single-entry kernel-rejection memo |
| Content type + idle | [0271](../adr/0271-content-type-hints-connector-content-type-and-screensaver-inhibit-bridge.md) | `a338a95c`, `bcf3d772`, follow-up | `wp_content_type_v1`; connector `content type` without forced modesets; `org.freedesktop.ScreenSaver` bridge in `tessera-idle` behind the `tessera-idle` IPC scope, including `SimulateUserActivity` forwarding (protocol v36) |
| VRR | [0272](../adr/0272-adaptive-sync-follows-fullscreen-ownership-and-is-proven-before-commit.md) | `78813a0d`, follow-up | `[[output]] vrr = off/on/auto` (default off); `TEST_ONLY`-proven `VRR_ENABLED`; Settings Display toggle + `ConfigEdit::SetOutput` persistence; protocol v36 `OutputInfo::vrr` (`capable`/`engaged`); VRR cursor-only commit throttling (`VrrCursorThrottle`) |
| Output transform | [0273](../adr/0273-output-transforms-compose-upright-and-rotate-once.md) | `3388885b`, `aba4e420`, `59b65482`, `b071e27c`, `062bf290`, follow-up | Shared logical↔physical mapping; rotated hardware cursor sprites + per-output CRTC placement (`OutputGeometry::logical_point_to_physical`); rotated absolute input; pre-rotated direct scanout only; compose upright and rotate once; union-scanout fallback refuses transforms with a diagnostic |
| Per-output color | [0274](../adr/0274-per-output-color-pipelines.md) | `f586da49`, `c75411bc`, `0b8082a4`, follow-up | Per-output pipeline resolution; post-assignment upgrade of an output to its own 10-bit/HDR target; per-output `HDR_OUTPUT_METADATA` blobs (from EDID luminances + `sdr_white_nits`) and per-output `SurfaceHdr::sdr_white_nits`; per-output KMS signaling and `wp_color_management_v1` descriptions; color-checked direct scanout; Vulkan-verified sRGB union blit into HDR targets (Slice 7) |
| Design records | [0275](../adr/0275-yuv-overlay-offload-requires-a-sampleable-composition-fallback.md), [0276](../adr/0276-multi-gpu-scanout-devices-and-cross-device-buffers.md), [0277](../adr/0277-subsurface-video-underlay-with-primary-hole-punching.md) | `60d6a3dc`, follow-up | YUV prerequisites (accepted); multi-GPU + video underlay (accepted and implemented, see below) |
| Multi-GPU | [0276](../adr/0276-multi-gpu-scanout-devices-and-cross-device-buffers.md) | follow-up | Every KMS card enumerated; deterministic single render device (`select_render_device`: override → active-output cards → internal panel/`boot_vga`/integrated); per-output `OutputScanoutDevice` (`dev_id`/`foreign`); independent `SecondaryScanoutCard` (own fd, planes, page-flip tracking, poll source, unplug isolation); foreign presentation by direct peer import else fenced `LinearStagingCopy`; per-output `PresentationGroup` partition; per-surface `linux-dmabuf` v4 `target_device` feedback (`set_output_dmabuf_scanout` / `refresh_surface_dmabuf_feedback`) |
| Video underlay | [0277](../adr/0277-subsurface-video-underlay-with-primary-hole-punching.md) | follow-up | Pure `plan_underlay` + `UnderlayActivityTracker` (fast path on `ContentType::Video`/YUV, bounded hysteresis for untagged RGB); Primary alpha-twin fourcc + `pixel blend mode` + `zpos` discovery; zero-reallocation `XRGB`/`ARGB` framebuffer coexistence; z-order hole punching (`punch_underlay_hole_rect`, `BlendMode::Src`); glass/backdrop-blur veto; underlay-only commit fast path |

Invariants added: `INV-ARCH-161`..`173` (see each ADR).

## Working environment

- **Optics pin.** The workspace pins Optics `v0.0.96`. A linked worktree
  whose `.cargo/config.toml` patches Optics to a sibling `../optics` checkout
  builds only while that checkout is at the pinned release (see
  [Dev Worktree](dev-worktree.md)).
- **Toolchain.** `rust-toolchain.toml` pins 1.97.1. It is resolved from the
  working directory, so it is skipped when cargo runs elsewhere; pass
  `+1.97.1`. A newer clippy reports lints this tree does not enforce.
- **Gates.** Run every gate, not just boundaries and ADRs:
  `package-conformity`, `check-boundaries`, `check-bootstrap-admission`,
  `check-vtables`, `check-adrs`, `check-docs`, `check-install-manifest`,
  `check-system-files`, `check-panics`. `check-panics` counts `.unwrap()` in
  `src/**/*_tests.rs` files that are not named `tests.rs`. A test helper file
  such as `geometry/surface_tests.rs` therefore has a zero baseline.
- **Tests.** `cargo test --workspace --exclude tessera-tests`, then
  `cargo test -p tessera-tests --test integration`. The integration suite
  needs `cargo build --workspace --bins` first, or `mcp_bridge` fails on a
  missing `tessera-mcp` binary.
- **Probe-client tests.** The `wp_content_type_v1` end-to-end tests in
  `crates/tessera-wayland/src/tests/popup_e2e.rs` are `#[ignore]` (they build
  `tests/fixtures/content_type_probe.c` with gcc and wayland-scanner). Run
  them with `--ignored` after any change to that protocol.

## Remaining work, in recommended order

### 1. Hardware validation and the overlay default

The prerequisite for everything else. Use
[How to Validate KMS Overlay Offload](../how-to/kms-overlay-validation.md),
including its new floating-shadow, focus-repaint, scaled, cropped, and
fractional-scale scenarios. Then validate:

- **Rotation.** Set `[[output]] transform = "90"` (then `180`, `flipped`) on a
  DRM output. Check that the desktop is upright, input lines up, screenshots
  are upright, lock and unlock show no stretched or rotated frame, and touch
  lands under the finger.
- **Per-output HDR.** Use an HDR panel (`hdr = true`, ST 2084 in EDID) next to
  an SDR monitor. The HDR panel should log
  `runs Hdr on its own target above the session's Sdr`. Its colors should be
  correct, PQ clients should scan out on it directly, and capture and lock
  frames should look right on it (see item 2).
- **VRR** with `vrr = "auto"` and a fullscreen game. Check for OLED flicker at
  low frame rates.
- **Content type** on an HDMI TV with a fullscreen game (Game mode, ALLM).
  Note whether the driver accepted the change without a modeset; i915
  usually defers it.

Record the results in the runbook's exit-criteria checklist and in the
[Support Matrix](verification/support-matrix.md). Once the checklist passes,
flip `OverlayPlanePolicy` to enabled by default (it is gated by
`TESSERA_OVERLAY_OFFLOAD`, read in `crates/tessera/src/runtime.rs`) and
record that in ADR-0268.

### 2. Per-output color: remaining edges (ADR-0274)

Slice 7 (union sRGB blit into upgraded HDR targets, verified on headless Vulkan
in `test_inv_arch_170_union_srgb_blit_into_hdr_target_encodes_pq_at_output_white`)
and per-output `HDR_OUTPUT_METADATA` blobs + `SurfaceHdr::sdr_white_nits` have
landed. Remaining edges:

- **Upstream `optics-gfx` UAF in `SurfaceColorOptions::offscreen_formats`.**
  `crates/optics-gfx/src/surface.rs` in Optics `v0.0.96` builds
  `offscreen_format_extension` with
  `options.offscreen_formats.iter().map(...).collect::<Vec<_>>().as_ptr()`,
  dropping the temporary `Vec` before `optics_gfx_surface_create`. Tessera's
  `DisplayColorMode::Hdr` path avoids this by omitting `offscreen_formats`
  (`optics-gfx` already chooses `RGB10A2` first for PQ), but
  `DisplayColorMode::SdrDeepColor` still passes `offscreen_formats: &[Rgb10a2Unorm]`
  and will hit `OPTICS_GFX_ERROR_INVALID_ARGUMENT` until Optics binds the
  `Vec` to a local variable and releases a fix.
- **Known edge.** Mirrors and mirror sources never upgrade, because mirror
  blits assume one encoding. Lifting that needs color-tagged mirror imports.

### 3. VRR follow-ups (ADR-0272)

Settings UI toggle + `ConfigEdit::SetOutput` persistence, protocol v36
`OutputInfo::vrr` (`capable`/`engaged`) exposure, and VRR cursor-only commit
throttling (`VrrCursorThrottle`) have landed. Only hardware validation across
panels (especially OLED low-framerate flicker) remains before considering
changing the default from `off` to `auto`.

### 4. Output transform follow-ups (ADR-0273)

Rotated hardware cursor sprites + per-output CRTC placement
(`OutputGeometry::logical_point_to_physical`) and union-scanout fallback
transform refusal with a warning diagnostic have landed. Remaining edges:

- **Mirrors and mirror sources.** `applied_output_transform`
  (`crates/tessera-desktop/src/output.rs`) keeps both at `Normal`.
  Transform-aware mirror blits (rotate the imported source export, project
  damage through both transforms) would lift that.
- **3D wallpaper** draws into a frame's own target, so transformed outputs
  show the 2D background (`begin_desktop_output_into_image`).

### 5. YUV overlay offload (ADR-0275)

This is cross-repository work and must follow ADR-0275's order. Never
advertise a format the composition fallback cannot sample (`INV-ARCH-171`):

1. optics-gfx: multi-plane dma-buf import and `VK_KHR_sampler_ycbcr_conversion`
   sampling, released as a new Optics version.
2. Adopt that release. This crosses the `v0.0.90`/`v0.0.91` breaking changes,
   so it is its own migration commit (`cargo xtask optics --set <TAG>`).
3. Multi-plane `linux-dmabuf` params (`crates/tessera-wayland/src/protocol/dmabuf.rs`
   rejects `plane_idx != 0`), a multi-plane `SurfaceDmabuf`, and multi-plane
   `AddFB2` in the KMS client import.
4. Advertise YUV only where the renderer imports it.
5. Program `COLOR_ENCODING` / `COLOR_RANGE` on the overlay plane.

### 6. Multi-GPU (ADR-0276, accepted and implemented)

The ADR's open questions are decided and recorded there:

- **Render device:** deterministic, never a blanket discrete-GPU choice. An
  explicit override wins; otherwise only cards that currently drive a connected
  output are considered, and among those the card with an `Internal` panel,
  then `boot_vga`, then an integrated GPU wins. A desktop whose monitors all
  hang off the dGPU therefore never renders on an idle iGPU, and a hybrid
  laptop keeps the dGPU asleep in RTD3 during desktop work.
- **Foreign outputs:** direct primary scanout is *supported* (zero-copy dGPU
  game on a dGPU-wired monitor); overlay/underlay offload is *disabled*; a
  foreign output may be a mirror *destination* but not a mirror *source*.
- **PCIe direction:** a cross-device copy is always a posted write into
  scanout-side linear memory, never an uncached cross-PCIe scanout read.

Implemented slices: multi-card discovery and `select_render_device`;
per-output `OutputScanoutDevice`; `SecondaryScanoutCard` with its own fd, plane
cache, page-flip tracking, poll source, and unplug isolation;
`present_foreign_target` (peer import, else `LinearStagingCopy` with fence wait
and copy-cost telemetry); `present_direct_scanout` on a foreign card; and
per-surface `linux-dmabuf` v4 feedback that re-targets `target_device` when a
window moves across cards.

Remaining hardware work: validate on a real hybrid laptop plus a USB-C dock
(peer import vs. staging copy per driver, unplug isolation, and
`target_device` re-feedback when a window crosses GPUs).

### 7. Video underlay (ADR-0277, accepted and implemented)

The ADR's open questions are decided and recorded there:

- **Engagement:** a dual-channel policy. `ContentType::Video` or a YUV fourcc
  engages immediately; an untagged RGB subsurface engages only after sustained
  in-place updates (`>= 15 fps` for `>= 500 ms`) and disengages after
  `1500 ms` idle or any geometry/crop change.
- **Order:** RGB first. Underlay's hard invariants are format-independent, so
  YUV (ADR-0275) plugs into the same pipeline later.

Implemented: pure `plan_underlay` with a stable rejection vocabulary
(`backdrop-overlap`, `primary-alpha-unsupported`, `no-underlay-plane`,
`not-video-active`, …); `UnderlayActivityTracker`; Primary alpha-twin fourcc,
`pixel blend mode`, and `zpos` discovery in `drm/planes.rs`; the
zero-reallocation `XRGB`/`ARGB` framebuffer pair; z-order hole punching
(`punch_underlay_hole_rect` with `BlendMode::Src`); the underlay-only commit
fast path; and `UnderlaySceneFacts::backdrop_overlaps_candidate`, which vetoes
underlay whenever a glass/blur sampling region intersects the candidate so a
blur can never sample a transparent hole.

Remaining hardware work: validate on a real KMS driver with browser and
`mpv --vo=dmabuf-wayland` video (activation, controls/subtitles above the hole,
shadow parity, `zpos` support per driver, region update cost, and clean
fallback when `TEST_ONLY` refuses the hole-punched set).

### 8. Smaller known gaps

- **Content type on i915.** A change waits for the next modeset that happens
  anyway. If TVs need it sooner, consider an opt-in that allows one modeset
  when a fullscreen game starts.
- **The overlay rejection memo holds one key.** Grow it only if a workload
  alternates between refused configurations.
- **KMS scaler filtering** differs from GPU sampling. Scaled overlays are
  geometry-equivalent, not bit-identical.

## Rules that still apply

- `tessera-composite::presentation` stays a pure policy layer.
  `tessera-platform` owns every DRM property, `TEST_ONLY`, and commit.
- **Plan / Prove / Present.** Nothing bypasses composition without a
  complete-set `TEST_ONLY`. A refusal always falls back to composition, and
  partial scanout is forbidden.
- Direct primary scanout and overlay offload are mutually exclusive per
  output per frame.
- The compositor binary stays D-Bus-free (ADR-0207). D-Bus belongs in
  companion daemons.
- A change to presentation behavior needs an ADR or ADR amendment, and
  `check-adrs` must pass.
- Keep each slice behavior-neutral for configurations it does not target.
  The landed work does this by gating on transform, pipeline, or policy.
