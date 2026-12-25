# Rendering and KMS Plane Reference

This page defines the observable rendering contract for direct DRM/KMS
sessions. Nested sessions always present a composited frame to the outer
compositor and do not own KMS planes.

For the design model, read
[Architecture](../explanation/architecture.md#platform-and-presentation).
For the decision history, read
[ADR-0101](../adr/0101-dual-presentation-paths-and-conservative-kms-plane-allocation.md)
and [ADR-0182](../adr/0182-fullscreen-frame-pacing-and-direct-scanout-fidelity.md).

## Presentation Plans

| Plan | Primary-plane source | Output composition | Selection rule |
|------|----------------------|--------------------|----------------|
| Composited | Compositor-owned dma-buf | gfx renders the desktop, clients, effects, shell, overlays, and capture work | Selected whenever any visible scene element or buffer constraint requires composition |
| Direct scanout | Client-owned dma-buf | The compositor output render is skipped | Selected only when one eligible client buffer is the complete physical presentation domain |

Direct-scanout eligibility keys on physical identity, not on the presence of a
protocol object. Fullscreen and maximized window states do not select either
plan. The plan follows physical coverage and the complete visible scene. A
borderless client can scan out without an XDG fullscreen request, while a
fullscreen client is composited when another visible element is present.

Normal DRM presentation is per output. Each physical output owns a
mode-sized compositor target with its own gfx ring, KMS primary slot, damage
scope, and page flip. An extended target renders only that output's logical
region; a mirror target reuses cached Vulkan imports of its source target's
DMA-BUF ring and blits only projected source/cursor damage with the fitted
letterbox, so the mirror CRTC never asks KMS to scale and steady-state mirror
frames avoid per-frame Vulkan image creation or full-screen blits (ADR-0246,
ADR-0250). A new target renders full for its first ring cycle, then uses
target-local damage. Absolute input devices can bind to a connector and use the
fitted content rectangle (ADR-0245). Retired client DMA-BUFs are released
immediately at the presentation boundary (and on composited `NoDamage` paths)
using the merged GPU render sync_file and/or KMS `OUT_FENCE_PTR`, with
`DMA_BUF_SYNC_READ` fence injection for implicit-sync clients (ADR-0250).

Capture, screenshot freeze, active streams, session lock, and an overlay-active
fallback use one dedicated union composition as their source. That image is
uploaded into every output target and presented through the target's own KMS
slot; it is not scanned as a union swapchain. Overview, Reel, live
previews, soft shadows, and workspace slides render per output.
The union path is also the fallback when a target cannot be built. Every composite image carries a lease
([Optics ADR-0168](https://github.com/ming2k/optics/blob/v0.0.88/docs/adr/0168-exported-dmabuf-image-leases.md): exported dma-buf image leases);
gfx refuses to reuse a ring slot while a target still samples or scans it.
Outputs that must share a scene generation form a presentation group (mirrors,
touching same-refresh outputs, and outputs touched by one spanning window).
A group is one atomic KMS commit; groups are independent and the loop paces at
the fastest group. Callbacks, presentation feedback, and damage acknowledgement
are scoped to the outputs that actually flipped, and feedback refresh follows
the target output's rate. Ring exhaustion is a retryable
`OPTICS_GFX_ERROR_BUSY`. A direct client flip remains independent of the composite
ring. When every physical output has its own covering opaque client and no
chrome/overlay needs composition, the runtime enters simultaneous direct
scanout on all of them, one target-scoped atomic commit per CRTC.

Virtual extend outputs (`OutputKind::Virtual`, `VIRTUAL-*`,
[ADR-0186](../adr/0186-session-scoped-virtual-extend-outputs-and-offscreen-output-streaming.md))
are **not** part of the physical presentation domain. Their windows are
excluded from the desktop framebuffer and scanout eligibility
(`[INV-ARCH-76]`): a window living only on a virtual output never disqualifies
direct scanout for a covering client on a physical output, and a stream that
targets a virtual output renders into its own offscreen target rather than
compositing the physical desktop.

## Output Ownership

Direct scanout, chrome stand-down, and wallpaper suspension share one resolved
verdict (`ADR-0183`): a visible, non-minimized toplevel *that placed its own
geometry* owns an output when its committed surface covers that output and
cannot let anything behind it show through. Maximized and tiled windows are
excluded — the compositor sized them, and chrome stays. `xdg_toplevel.set_fullscreen`
is an additional *declaration* input, so a client that asked for fullscreen owns
the presentation during the configure round-trip.

`Server::space_use()` produces the verdict once per frame; chrome receives it as
`ChromeUpdate::SpaceUse` and never infers it from the window snapshot. This is
why a game that emulates fullscreen by resizing — rather than sending
`set_fullscreen` — still reaches the direct plan.

## Direct-Scanout Eligibility

Every condition in this table must hold for the direct plan.

| Area | Required condition |
|------|--------------------|
| Scene | Exactly one client dma-buf surface is visible and it is the single toplevel surface |
| Other buffers | No SHM client surface, popup, subsurface, protocol overlay, or second dma-buf surface is visible |
| Coverage | Buffer dimensions match the physical presentation domain (mode-sized direct scanout geometry, [ADR-0324](../adr/0324-page-flip-receipts-over-crtc-out-fences-and-direct-scanout-geometry.md)) and its origin is `(0, 0)` |
| Geometry | Buffer transform is normal. An active `wp_viewport` is allowed only as an identity mapping: its source covers the complete physical buffer at `(0, 0)` and its destination equals the complete logical output |
| Opacity | The format has no alpha channel, or the declared opaque region covers the complete logical surface. The logical surface is the viewport destination where one is set, otherwise the viewport source size, otherwise the buffer dimensions divided by the buffer scale |
| Shell | No visible shell pixels, `PrivacyIndicator` ([ADR-0313](../adr/0313-privacy-indicator-outranks-every-presentation.md)), `WorkspaceGlowFilter` ([ADR-0315](../adr/0315-minimalist-cool-white-workspace-edge-glow.md)), `Ink` ([ADR-0316](../adr/0316-live-screen-annotation-glass.md)), Vista, Reel, or transition requires composition. Ordinary chrome stands down when a client owns the output (ADR-0183), so a window that fills the output does not block itself. |
| Capture | No frame capture, screenshot freeze, or Interaction Domain capture is pending |
| Session | The session is unlocked and the presentation target is active |
| Cursor | The cursor is hidden or every active output has a compatible hardware cursor plane |
| KMS format | Every active primary plane accepts the client format and modifier |
| Synchronization | Explicit acquire fences use `IN_FENCE_FD` when supported; page-flip completion receipts use CRTC `OUT_FENCE_PTR` ([ADR-0324](../adr/0324-page-flip-receipts-over-crtc-out-fences-and-direct-scanout-geometry.md)) with two-slot staged DMA-BUF pacing and minimal `FB_ID`-only atomic async flips ([ADR-0325](../adr/0325-two-slot-staged-dmabuf-and-minimal-atomic-async-scanout.md)) |
| Atomic commit | The kernel accepts the complete atomic plane request |

Client damage does not by itself block direct scanout. Damage regions are
forwarded to KMS through `FB_DAMAGE_CLIPS` when the selected primary planes
support the property.

### Redundant Work Under An Opaque Fullscreen Surface

When one opaque surface covers the whole presentation domain, work that cannot
reach an output pixel is elided:
- the desktop wallpaper; its clock
  keeps advancing so unfullscreening resumes in step, and
- compositor window shadows, including their offscreen mask pass and Gaussian
  blur dispatches, for windows the surface fully covers.

Window shadows are only elided for the plain client scene. Vista replaces
the client scene with a thumbnail grid and draws no shadow layer, so it keeps the
complete window set.

This is the same principle as the occlusion-elision rule in
[ADR-0181](../adr/0181-canonical-chrome-prepass-seam-occlusion-elision-and-deferred-scanout-ownership.md):
an elided base pass requires a scene in which the elided content is provably
invisible.

## Composition Rejection Reasons

Direct-scanout rejection telemetry uses the following stable labels.

| Label | Meaning |
|-------|---------|
| `session-locked` | The lock scene owns the output |
| `capture-pending` | Output, screenshot, or Interaction Domain capture requires a composited frame |
| `screenshot-freeze` | A screenshot freeze session owns the visible frame |
| `surface-transition` | A client-surface transition is active |
| `vista` | Overview mode is visible |
| `window-switcher` | Reel is opening, visible, or closing |
| `visible-shell-pixels` | Shell chrome contributes pixels to the output |
| `client-overlay` | A scene overlay (IME popup, drag icon, or client cursor surface) is visible, not a KMS overlay plane |
| `software-cursor` | A visible cursor must be drawn into the compositor frame |
| `shm-client-surface` | A visible client surface uses SHM rather than dma-buf |
| `no-dmabuf-candidate` | No client dma-buf can supply the primary plane |
| `multiple-dmabuf-surfaces` | More than one client dma-buf surface is visible |
| `not-single-toplevel` | The only dma-buf is not the complete toplevel scene |
| `non-trivial-transform` | The candidate's buffer transform differs from the output transform (ADR-0273) |
| `non-zero-origin` | The candidate does not begin at physical origin `(0, 0)` |
| `viewport` | The candidate uses a `wp_viewport` that is not an identity mapping: its source does not cover the complete physical buffer at `(0, 0)`, or its destination does not equal the complete logical output |
| `geometry-mismatch` | The candidate dimensions do not match the physical domain |
| `not-fully-opaque` | Alpha may expose content below the candidate |
| `color-mismatch` | The candidate's color description (untagged means sRGB) is not the output pipeline's encoding, so it must be converted (ADR-0274) |
| `plane-unsupported` | The primary-plane format or modifier intersection rejects the buffer |
| `kms-rejected` | KMS rejected an otherwise plausible direct atomic commit |

A `visible-shell-pixels` rejection also names the first chrome component that
claims visible pixels, for example `visible-shell-pixels (Pivot)`.

Telemetry is driven by state changes, so a steady game or video writes nothing:

| Level | When | Example |
|-------|------|---------|
| `info` | A plausible full-output candidate becomes blocked, or its blocker changes | `direct scanout blocked: visible-shell-pixels (Pivot)` |
| `debug` | The candidate acquires the primary plane | `direct scanout active for 0x34325258 (mod 0x0); composite bypassed` |
| `warn` | One blocker holds a plausible candidate for 30 s (once per episode) | `direct scanout blocked for over 30s by visible-shell-pixels (Pivot) …` |
| `warn` | At startup, a transient chrome component already claims visible pixels | `chrome claims visible pixels while idle and will block direct scanout: Pivot` |
| `debug` | Every 5 s: current block, recent rejection counts, and session totals | `scanout summary: current block: none; …; totals: direct=… blocked-candidate=… desktop=…` |

Ordinary desktop states with no candidate never log above debug. To watch the
decision live, run `journalctl --user -f -g 'direct scanout'`.

Every `Chrome` component must implement `requires_composition` explicitly;
the trait has no default. The compositor-chrome tests in
`tessera-shell-compositor` (`idle_compositor_chrome_never_blocks_direct_scanout`,
`fullscreen_client_leaves_no_compositor_chrome_requirement`) and the ordinary
shell-chrome tests in `tessera-shell-client`
(`idle_shell_client_chrome_never_blocks_direct_scanout`,
`fullscreen_client_leaves_no_shell_client_composition_requirement`) register each
process's chrome stack and assert that it stands down. Add a new component to
the matching fixture when you register it in either host.

## Client Buffer Release

A client `wl_buffer` is the client's memory, and its release timing is a
protocol obligation rather than a pacing knob.

- A buffer that a presented frame has **not** sampled or scanned out is released
  (`wl_buffer.release`, or `immediate_release` for an explicit-sync release) on
  the commit that supersedes it, independent of vblank. An uncapped client
  therefore renders at its own rate instead of blocking in its swapchain.
- A buffer a presented frame **did** sample is deferred until that frame retires.
  This covers both the composited path (the renderer borrowed the buffer's
  texture) and the direct-scanout path (KMS is scanning it out).
- A retained close-ghost (`ADR-0029`) owns its buffer until the ghost expires.

See `[INV-ARCH-70]` and
[ADR-0182](../adr/0182-fullscreen-frame-pacing-and-direct-scanout-fidelity.md).

## Client Framebuffer Caching

Direct scanout imports the client's dma-buf as a KMS framebuffer. Those imports
are cached in a bounded LRU keyed by the buffer's file identity plus its complete
layout (dimensions, stride, plane offset, format, and modifier), so a steady
swapchain rotation reuses one framebuffer per buffer instead of issuing a fresh
import and a matching teardown every frame. An evicted entry is destroyed only
once no in-flight commit references it.

## Output Layers, Scene Layers, and KMS Planes

These are three different concepts (ADR-0234):

- A **scene layer** is z-order, damage, and effects inside one framebuffer:
  wallpaper, client surface trees, chrome, protocol overlays, and the
  software cursor. Scene layers do not allocate KMS resources.
- An **output layer** is an independently scanned-out source with its own
  buffer and update contract: primary, cursor, or overlay.
- A **KMS plane** is the kernel object that binds an output layer to a CRTC.

Background and always-on-top are scene semantics. The wallpaper is painted as
the first scene layer into Primary; it is not a “background plane”.
Always-on-top is the window-stacking band, not an overlay plane.

| Output layer | Allocation | Content contract | Direct-scanout effect |
|--------------|------------|------------------|-----------------------|
| Primary | Exactly one per active CRTC | Either the compositor framebuffer or the direct client framebuffer in one atomic commit | Owns the selected presentation plan |
| Cursor | At most one compatible ARGB8888 linear plane per active CRTC | Compositor-owned cursor sprite; allocation maximizes coverage across all CRTCs | Allows a visible cursor without reclaiming the primary plane |
| Overlay | Discovered per CRTC; enabled by default under `TESSERA_PRESENTATION_MODE=auto` (ADR-0291) | One topmost, opaque, single-surface client window; no chrome, cursor, effects, or scene composition | Offloads that client from the composite; rejection falls back to Underlay / composition |

Direct scanout, overlay offload (above Primary), and video underlay (below
Primary) are governed by a single unified `PresentationPolicy` (ADR-0291):

| Bypass | Where the client's pixels go | Default | Override |
|--------|------------------------------|---------|----------|
| Direct scanout | Full-output Primary plane | **on** | `TESSERA_PRESENTATION_MODE=composite` |
| Overlay offload | On a plane **above** a composited Primary | **on** | `TESSERA_PRESENTATION_MODE=composite` |
| Video underlay (ADR-0277) | On a plane **below** Primary, with a transparent hole punched in Primary | **on** | `TESSERA_PRESENTATION_MODE=composite` |

Every bypass tier is evaluated per output in priority order (`DirectScanout` →
`Overlay` → `Underlay` → `Composite`) and must pass one complete-set atomic
`TEST_ONLY` before scanning out. Refusals are memoized once and fail closed to
the next tier without tearing or blanking.

A missing cursor plane is not a startup failure. The cursor falls back to
software composition, which blocks direct scanout while the cursor is
visible. The cursor is a cursor output layer, never a generic overlay: it
needs asynchronous position updates and hotspot semantics that overlay planes
do not provide.

The runtime checks all planes on the candidate output. A single plane must
accept the buffer format, modifier and any acquire fence together. The
backend validates the complete plane set in an atomic request before use.

### Visible desktop damage

On the ordinary desktop a stable surface update only needs to repaint its
visible part. The damage tracker subtracts guaranteed opaque interiors higher
in the mixed SHM and DMA-BUF paint order. It leaves room for filtering at
edges and conservatively repaints on movement, opacity changes and restacking.
The server retains unpresented damage until it is consumed. A hidden update
can therefore skip a frame and still appear when uncovered. Preview and
offload paths have their own damage requirements.

Both SHM and DMA-BUF textures retain raw buffer orientation. Drawing applies
the Wayland buffer transform and viewport to the same logical placement used
for damage. Opaque-region optimization selects the largest clipped rectangle
among the first 64 entries and blends the remainder. Disconnected islands
never establish opacity in the gap between them. See [ADR-0310](../adr/0310-visible-damage-and-overlay-color.md)
for the coverage rules. Use [`tessera system frame-stats`](cli.md#live-system-commands)
to compare GPU target damage and repaint percentages.

### Overlay Candidate Policy

The candidate contract is deliberately narrow (ADR-0235): at most one overlay
per output, and it must be a topmost, single-surface, fully opaque dma-buf
toplevel whose buffer mapping a plane can express, inside one output, not overlapped by
chrome or a software cursor, and free of color conversions, transitions,
attention or modal feedback, captures, streams, overview, Reel, and
session-lock state.

A floating window that casts a compositor shadow is still a candidate
(ADR-0269). The shadow is outer decoration and never blends over the window's
pixels. While the window is offloaded, Primary keeps painting its shadow at the
window's z-order and skips only the client surfaces. Activation changes,
moves, and resizes damage Primary over the shadow's reach, so the overlay-only
path never leaves a stale shadow.

Plane-expressible means a normal buffer transform and a composited rect equal
to the window rect. A `wp_viewport` crop or a buffer of a different size from
the target is allowed (ADR-0270). `SRC_*` carries the 16.16 buffer source,
`CRTC_*` carries the target, and the complete-set `TEST_ONLY` proves the plane
can scale between them. KMS does not advertise scaling limits, so the planner
never guesses them. A configuration the kernel refused is remembered and
offered again only once something about it changes, so an unscalable video
costs one fallback rather than one per frame.

Wallpaper, chrome, menus, notifications, shadows themselves, effects,
translucent windows, and always-on-top as a policy are never candidates. Overlay content
damage belongs to the overlay plane; geometry, stacking, or visibility changes
must repaint the old and new Primary rectangles.

Direct primary scanout takes precedence (ADR-0237): overlay is evaluated only
when Primary is composited. A direct-scanned client owns the whole output and
has no compositor framebuffer underneath an overlay, so direct primary and
overlay never coexist in one frame. The backend rejects that combination even
if the runtime regresses.

All three bypass paths compare RGB primaries and transfer with the target
output. Explicit sRGB on an SDR output can qualify. ICC and mismatches
require composition. For YUV video buffers (NV12 / P010), the DRM backend
programs and validates `COLOR_ENCODING` (BT.601 / BT.709 / BT.2020 matrix) and
`COLOR_RANGE` (limited / full) against plane capabilities so proven video
children can bypass above Primary (`Overlay`) or below Primary (`Underlay`)
when explicit compatible YUV metadata and plane geometry hold; untagged or
unsupported YUV combinations fall back to GPU composition
([ADR-0343](../adr/0343-video-plane-assignment.md),
[ADR-0346](../adr/0346-video-plane-visibility-and-commit.md)). Debug logging
reports policy decisions under the selected presentation mode.

Under the default `TESSERA_PRESENTATION_MODE=auto` policy (ADR-0291), an
accepted topmost single-surface candidate excludes its client surface from the
Primary scene (its shadow stays), commits the overlay plane with Primary and
Cursor in one atomic set, and retires the client buffer with the page flip.
Rejection falls back to Underlay / composition. The overlay-only commit
(ADR-0268) updates just the overlay plane when an in-place buffer swap leaves
Primary undamaged. Any Primary damage, including a focus change that alters the
offloaded window's shadow, takes the full path. Hardware validation scenarios
live in [How to Validate KMS Overlay Offload](../how-to/kms-overlay-validation.md).

## Content Type

Clients describe their content through `wp_content_type_v1` (none, photo,
video, game; ADR-0271). The type is double-buffered per surface and folds
over a window's surface tree with game > video > photo > none. An output
presents a type only while a fullscreen window covers it; an ordinary
desktop is "none" whatever its windows declare.

On connectors that expose `content type` (typically HDMI), the DRM backend
maps the output's type to "No Data", "Photo", "Cinema", or "Game". Some
drivers treat a change as modeset-class, so it is applied only when a
connector-only `TEST_ONLY` without `ALLOW_MODESET` accepts it, or inside a
modeset that happens anyway. A content type never causes a blank.

## Adaptive Sync

`[[output]] vrr` selects off (default), on, or auto per output (ADR-0272).
Auto engages adaptive sync while a fullscreen window owns the output (any
content except a declared still photo) and keeps a fixed rate otherwise. The
signal is fullscreen ownership rather than the direct-scanout decision,
because direct scanout flips whenever the pointer or chrome appears.

`VRR_ENABLED` is programmed only on connectors whose `vrr_capable` reads 1.
A change is proven with a CRTC-only `TEST_ONLY`, and commits carry only the
accepted value, so a refusing driver never fails presentation. The redraw
state machine already follows the client's rate. `wp_presentation` reports
the mode period, the fastest rate, which the protocol allows for
variable-rate outputs.

Cursor-only atomic commits are always deferred while a content flip is in
flight (so concurrent cursor updates never contend for the CRTC's kernel
modeset lock). When idle, fixed-refresh outputs pace cursor-only commits to
the display's refresh interval (coalescing high-polling-rate mice to at most
one atomic commit per physical refresh), while adaptive-sync outputs pace to
the client's recent frame cadence (bounded to 16–42 ms) so pointer motion
cannot drag a VRR panel out of its low-rate operating point.

IPC protocol 36 reports both axes per output: `OutputInfo::vrr.capable`
(hardware) and `OutputInfo::vrr.engaged` (the runtime's live decision), and
`DisplayStatus::vrr_modes` carries the persisted `[[output]] vrr` choice.

## Multi-GPU Scanout

Every KMS card that drives a connected display becomes a scanout device
(ADR-0276). One card stays the single render device and is chosen
deterministically: an explicit `TESSERA_RENDER_DEVICE`/`TESSERA_DRM_DEVICE`
override first, otherwise only cards with an active output, preferring an
internal panel, then the boot-VGA device, then an integrated GPU. A desktop
whose monitors all hang off the discrete GPU therefore never renders on an idle
iGPU, and a hybrid laptop keeps the dGPU asleep on the desktop.

An output records its `scanout_device` (`dev_id`, `foreign`). Composing for a
foreign output either imports the render target's dma-buf directly on that card
or copies it with a fenced posted write into scanout-side linear memory; it
never reads render-GPU VRAM across PCIe during scanout. Direct client scanout
stays available on foreign outputs (so a dGPU game on a dGPU-wired monitor is
still zero-copy), while overlay and underlay offload are refused there in the
first iteration. `linux-dmabuf` v4 per-surface feedback advertises the scanout
GPU of the output the surface occupies as its preferred `SCANOUT` tranche
`target_device`, and re-sends when a window crosses GPUs.

## Video Underlay

A single opaque dma-buf *subsurface* can sit on a plane *below* Primary while
Primary punches a transparent hole at that subsurface's z-order (ADR-0277), so
browser and player video keeps its controls, subtitles, and overlapping windows
composited above it. This is the complement of overlay offload, which needs one
topmost single-surface window. Both are **enabled by default** under
`TESSERA_PRESENTATION_MODE=auto` (ADR-0291); `TESSERA_PRESENTATION_MODE=composite`
disables all hardware plane bypasses.

For color-compatible RGB, `wp_content_type_v1` "video" signals immediate
activity, and YUV fourccs engage immediately without waiting for hysteresis. An
untagged RGB subsurface engages only after sustained in-place updates (about
15 fps for half a second), leaving Primary opaque `XRGB` for static content. Any glass/blur backdrop region that overlaps
the candidate vetoes the underlay, because a blur sampling a transparent hole
would show black instead of video. The hole is proven with the complete plane
set under `TEST_ONLY` (Primary alpha twin fourcc, premultiplied blending, and a
`zpos` strictly below Primary), and a refusal composes the subsurface normally.

## Output Transform

`[[output]] transform` applies on the DRM backend to extended outputs that no
mirror copies (ADR-0273). Such an output takes an upright slice of the shared
framebuffer, so capture, streams, and damage stay upright. Its per-output
target composes the scene into a retained upright image, repainting only this
frame's damage, then draws that image once under the transform matrix into
the mode-sized target. The copy covers the scanout slot's own repaint
history. Union frames (capture, lock, screenshot freeze) are drawn into the
target under the same matrix.

While any output is transformed the pointer is composited, absolute input
rotates through the same mapping, direct scanout accepts only buffers whose
`buffer_transform` equals the output transform, and overlay offload is
refused.

## Primary-Plane State

Software state describes the content from the last successful presentation;
it does not describe a planned or attempted commit.

| Event | Resulting state |
|-------|-----------------|
| Startup or presentation-target invalidation | Unassigned |
| Successful compositor commit | Composited |
| Successful client direct commit | Direct scanout, owned by that surface |
| Failed direct or compositor commit | Unchanged |
| Output power loss, topology loss, or backend device-epoch loss | Unassigned |

Leaving direct scanout forces full compositor damage and invalidates cached
backdrop inputs. The software state changes to composited only after the
fallback framebuffer has been accepted.

## Backdrop Capture and Material Dispatch

A frosted or liquid-glass material captures the desktop beneath its bodies and
filters it (ADR-0253, ADR-0277). The cost model is one capture pass plus one
blur plus one material dispatch **per frame that repaints a body**, and there is
no cross-frame reuse of the filtered result:

- The capture pass re-draws the wallpaper and the client scene into an image
  sized to the union of the bodies' padded reaches, scoped to those regions.
- The blur runs over that capture at full physical resolution. Downsampling was
  rejected (Optics ADR-0163): liquid-glass refraction samples the sharp capture
  directly, and a downsampled source smears behind a sharp lens edge.
- The material's compute dispatch filters the blurred capture into the slab the
  output pass draws under chrome.

What decides whether a frame pays for it is damage. `BackdropPlan::widen`
(ADR-0253, `[INV-MAT-09]`) expands any damage rect that intersects a body's
sampling reach — the body padded by three sigmas plus the lens reach — to that
whole body, because the body *shows* a blur of what surrounds it. A video
playing under or beside a glass dock therefore repaints the dock every frame,
which is the intended semantics and the dominant steady-state cost of a
backdrop-sampling material. `[appearance] material = "opaque"` (the default)
pays none of it: `ChromeBackdrop::release` drops every filter and capture when
the effective material stops sampling the backdrop.

The only cross-frame reuse is of the *filter objects* and the capture image
itself, keyed by `(output, frame slot)` and reallocated only when the capture
size changes — not of their contents.

## Reel Transition

Reel opens and closes in the following sequence.

1. Mark Reel as a composition requirement before planning the frame.
2. Reject direct scanout with `window-switcher`.
3. Render a full compositor frame containing the current client scene and
   Reel.
4. Reclaim the primary plane after the compositor atomic commit succeeds.
5. Keep the existing client's fullscreen state and Wayland keyboard focus
   unchanged while previewing candidates.
6. Raise and focus the selected window when Reel closes.
7. Re-enter direct scanout on a later frame only if the resulting scene passes
   every eligibility condition again.

Canceling Reel retains the original focus. It does not send a
fullscreen configure round trip merely to display compositor chrome.

## Diagnostic Messages

| Log fragment | Interpretation |
|--------------|----------------|
| `plane allocation` | Reports assigned primary and cursor planes, per-CRTC overlay candidates, and the current overlay policy |
| `direct scanout active` | A client framebuffer successfully acquired the primary plane |
| `compositor reclaimed the primary plane` | A compositor framebuffer successfully replaced a direct client framebuffer |
| `direct scanout blocked` | A plausible full-output candidate failed an eligibility condition. Logged once per change, with the blocking chrome component named for `visible-shell-pixels` |
| `direct scanout blocked for over 30s` | One blocker held a plausible candidate for 30 s. If nothing visible explains it, that component is not standing down |
| `chrome claims visible pixels while idle` | Startup self-check: the named transient chrome would block direct scanout before any interaction |
| `scanout summary` | Debug-level periodic summary: the current block, recent rejection counts, and direct / blocked-candidate / desktop frame totals |
| `direct scanout failed; compositing instead` | A non-policy backend error rejected the direct attempt and composition was selected |
| `cursor-plane ... rejected` | KMS rejected the cursor portion of the request; the next frame uses a software cursor |

Follow [How to Run tessera on Bare Metal](../how-to/bare-metal-drm.md) to verify
these transitions on real hardware.
