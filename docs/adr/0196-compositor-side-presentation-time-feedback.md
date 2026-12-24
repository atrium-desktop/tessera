---
id: ADR-0196
title: "Compositor-side presentation-time feedback (adopting Optics ADR-0122)"
status: accepted
date: 2026-10-27
scope: wayland/presentation, wayland/server, optics-interop
superseded_by: null
negative_knowledge: true
---

# 0196. Compositor-side presentation-time feedback (adopting Optics ADR-0122)

- Status: Accepted
- Date: 2026-10-27
- Deciders: Tessera Maintainers
- Amends: [ADR-0077](0077-presentation-domain-redraw-state-machine.md)
- Adopts: Optics [ADR-0122](https://github.com/ming2k/optics/blob/main/docs/adr/0122-compositor-driven-presentation-pacing.md)
- Amended by: [ADR-0210](0210-performance-core-affinity-allocation-zero-copy-strided-uploads-and-quiescent-lens-lifecycle.md) — *Performance-Core Affinity Allocation, Zero-Copy Strided Uploads, and Quiescent Lens Lifecycle*

---

## Context and Problem Statement

Optics `v0.0.62` retired client-side timer pacing across its three backends
(Optics [ADR-0122](https://github.com/ming2k/optics/blob/main/docs/adr/0122-compositor-driven-presentation-pacing.md)).
An Optics host now asks the compositor *when* to draw (`wl_surface.frame`) and
learns the display's real refresh interval from
`wp_presentation_feedback.presented`. Its Wayland backend keeps
`refresh_ns = 0` until a compositor reports one, and a 0 period means the host
paces on its "refresh not learned yet" fallback — so on a 120/144 Hz panel an
Optics window stays at the fallback cadence no matter how well the panel
performs (`[INV-PACE-02]`).

Tessera bound the `wp_presentation` interface vtables from the start, but never
created the global. [ADR-0077](0077-presentation-domain-redraw-state-machine.md)
records why: a feedback request has to be tied to the surface commit it stands
for and completed from the presentation of *that* frame, and the single-threaded
redraw machine did not carry that association. The deferred decision left the
protocol in the tree but unadvertised, with a test pinning the absence.

This record is the deferred half. It does not change how Tessera paces its own
output — the DRM copy is already display-locked — it is the *report* Optics needs
back: which frames reached the display, when, at what refresh, and in what order.

## Decision Drivers

- A client cannot infer refresh rate from `wl_output.mode` alone reliably
  (VRR, mode switching), and Optics deliberately reads it from presentation
  feedback.
- Feedback must never describe a frame the client did not see: an occluded,
  unmapped, or destroyed surface must not be reported as presented.
- The compositor must not invent capability. A nested backend owns no vblank,
  so it must be able to say "refresh unknown" rather than fabricate 60 Hz.
- Resource lifetime has to be airtight: feedback objects are created by the
  client but are one-shot and destroyed by the server, and a client disconnect
  must not leave a dangling pointer queued for a later presentation.

## Considered Options

- **Advertise `wp_presentation` and complete feedback from the presented
  frame.**
- **Keep the protocol unadvertised** and rely on `wl_surface.frame` alone.
- **Advertise the protocol but complete every feedback with an estimated
  callback clock.**

## Decision Outcome

Amended 2026-12-24. The Wayland presentation-time protocol associates
feedback with a surface commit and calls for its realized presentation
time once known. A successful nonblocking atomic ioctl establishes that
KMS accepted a frame. The corresponding page-flip event establishes
when scanout began. Keep these lifecycle points separate.

### 1. Select the commit at submission

A client requests feedback for its next surface commit. After a successful
submission, the runtime passes the sampled surfaces, outputs and an output
receipt resolver to the server. Composition, direct scanout and auxiliary
planes use the same path. A surface's selected output, refresh period and
one-shot requests stay attached to that submission. Subsequent commits,
moves and visibility changes cannot redirect them. Frame callbacks retain
their existing pacing policy. Cursor-only and no-damage cycles still have
no sampled content.

### 2. Complete physical feedback on the matching CRTC event

Reuse the existing `FlipReceipt` shared by the platform and consumers
of display completion. The CRTC owner publishes a single stamp per
accepted submission. A foreign staging job forwards that stamp only
once its own scanout completes. The server resolves the waiting requests
after backend dispatch. It sends `sync_output` for every matching live
binding of the requesting client before `presented`.

- Use the kernel timestamp when the card supplies monotonic event times.
  Otherwise sample CLOCK_MONOTONIC at event dispatch and omit HW_CLOCK.
- Extend the kernel's 32-bit vertical retrace sequence within the CRTC
  epoch. Different outputs can complete independently.
- Report HW_COMPLETION and only set VSYNC on synchronized flips. Leave
  ZERO_COPY unset without proof for the individual surface.
- Freeze the output period at submission. Version 1 clients receive zero
  refresh during variable refresh. Version 2 can use the nominal rate.
- Missing or retired physical receipts cannot certify display. Discard
  the associated requests. Unmap discards unsent content. Destruction
  drains outstanding requests and disconnect unlinks destroyed resources.

### 3. Software outputs

Headless, nested and offscreen presentation retain their software
completion point, per-frame ordering and zero hardware flags. Unknown
refresh is zero. No physical receipt or artificial delay is introduced.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-84] Presentation Feedback Is Commit-Correlated`: a
  `wp_presentation_feedback` may be completed as `presented` only from a frame
  that sampled the requested commit. Discard updates that never reach a
  presentation and unlink requests on teardown.
- `[INV-ARCH-85] No Fabricated Presentation Timing`: the `refresh` field is the
  real domain presentation period or `0`; the timestamp is `CLOCK_MONOTONIC`;
  no capability flag is set that the compositor cannot substantiate from the
  presentation path.
- `[INV-ARCH-86] One Presentation-Period Derivation`: use the selected
  output's mode for its nominal refresh interval. Independent outputs
  must not inherit another panel's rate. The shared physical domain
  fallback uses `presentation_domain_period_ns`, which excludes virtual
  stream targets and selects the slowest known physical rate. See
  [ADR-0185](0185-per-output-presentation-domains.md) for grouping.
- `[INV-ARCH-84]` is enforced structurally: `PresentedSurfaces` makes "no frame
  reached the display" a distinct value from "this frame drew everything", so a
  cursor-plane-only commit or a no-damage cycle completes no
  `wp_presentation_feedback` at all, and a composited frame completes only the
  surfaces it actually sampled.

## Amendments

### 1. One presentation-period derivation

The first implementation derived `refresh` from the fastest physical output
(`.max()` over `refresh_mhz`) while the compositor's own scheduler derived its
cadence from the slowest (`.min()`). On a single-output desktop the two agree;
on a 165 Hz + 60 Hz desktop the compositor presented at 60 Hz but advertised
the 6.06 ms period of the 165 Hz panel, so an Optics host (`iris_pacer`, Optics
ADR-0122) paced to 165 Hz, over-committed, and dropped frames — the exact
misattribution this ADR exists to prevent, inverted.

The shared-domain implementation moved both sites to
`presentation_domain_period_ns`. That function
filters to physical outputs itself, because a first attempt unified only the
arithmetic and left the two sites reading different output sets (the scheduler
over `output_infos`, which includes virtual outputs; the feedback over
`physical_outputs`).

### 2. `[INV-ARCH-84]` was violated by four of six call sites
Originally, `send_frame_callbacks` paced clients (`wl_callback.done`) and
completed `wp_presentation_feedback` at six call sites. Only the two
paths that actually present a frame (composited, direct scanout) know which
surfaces were sampled; the cursor-only commit and the no-damage cycle rendered
nothing, yet completed `presented` for every presentation-visible surface — on
an otherwise idle desktop, merely moving the mouse told every client its frame
had reached the display, with a fabricated timestamp.

The `PresentedSurfaces` parameter makes the distinction unavoidable at the type
level: `Nothing` completes nothing, `Sampled` completes exactly the sampled
resource ids (or every visible surface when the frame also drew preview
sources it cannot enumerate), and `All` covers per-output capture that renders
its whole scene. Frame callbacks still fire in every case, because they are the
client's draw clock and unrelated to presentation accounting.

### 3. The nested backend fabricated a 60 Hz domain

`NestedHost::output_infos` reported `refresh_mhz: 0`, so the domain derivation
fell back to a hardcoded 16.667 ms — the inner desktop paced and advertised
60 Hz no matter what the host presented at. The `wl_output.mode` listener was
already bound but its handler was an empty stub, so the one signal that carries
the host's real cadence was discarded.

`on_output_mode` now adopts the `CURRENT` mode's `refresh` (millihertz, matching
`wl_output` and `OutputMode::refresh_mhz`), so nested sessions on a 120/144 Hz
host pace correctly. A non-current mode is still ignored — it names a rate the
host is not presenting — and `0` still means "not yet known", which the domain
derivation treats as unknown rather than inventing 60 Hz.

### 4. Physical completion follows the selected output

With per-output submission, a faster panel can complete before its
neighbors. A shared session clock loses that distinction. Keep the
selected connector and its nominal mode together with its flip receipt.
A submit-time software timestamp can lead scanout by a refresh period
or more, even when the renderer submits every frame on time.

## Rejected Alternatives & Negative Knowledge

### Keep the protocol unadvertised

- **Why considered**: it is the current state, it is safe, and Tessera's own
  scanout does not need the protocol.
- **Why rejected**: it makes Tessera an opaque compositor for every Optics host
  that paces on display feedback. Those hosts degrade to a fixed fallback
  cadence on high-refresh panels, and the failure appears as the host's fault
  (micro-stutter, a soft frame rate), which is precisely the misattribution
  `docs/dev/internals/investigations/fullscreen-frame-pacing.md` exists to correct.

### Advertise but complete with an estimated callback clock

- **Why considered**: it needs no presentation-path plumbing — the
  frame-callback timestamp is already at hand.
- **Why rejected**: [ADR-0077](0077-presentation-domain-redraw-state-machine.md)
  already prohibited it. An estimated deadline is a scheduling guess, and a
  client that subtracts its own `CLOCK_MONOTONIC` reading from a guess computes
  a latency that is not a latency. For DRM the event timestamp belongs to the
  CRTC that actually presented the submitted content.

## Consequences

### Positive

- An Optics host learns the real refresh interval and presentation latency from
  Tessera, and can pace to a 120/144 Hz panel instead of its fallback.
- `discarded` is delivered promptly on unmap and teardown, so a client's
  feedback bookkeeping cannot leak or stall across a window close.
- Software outputs report zero hardware flags and the known refresh period.

### Negative / Trade-offs

- Physical feedback arrives later than the frame callback. A sampled
  request stays live until its output completes or retires. The kernel
  event approximates display timing and excludes unknown panel latency.
- **Occluded surfaces wait.** A surface that is mapped but not sampled by any
  presented frame keeps its feedback queued until it is next presented or
  destroyed; the client is not told about a frame it did not see. This matches
  other compositors but means a fully hidden window's feedback resolves on the
  next visible frame rather than immediately.
