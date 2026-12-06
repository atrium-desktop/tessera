---
id: ADR-0286
title: "Video underlay is its own policy: bypassing composition below Primary is not the overlay-validation gate"
status: accepted
date: 2026-12-06
scope: tessera, tessera-platform, docs/reference
superseded_by: null
negative_knowledge: true
---

# 0286. Video Underlay Is Its Own Policy

- Status: Accepted
- Date: 2026-12-06
- Deciders: Tessera Maintainers
- Amends: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md), [ADR-0268](0268-per-output-overlay-offload-and-overlay-only-commits.md)
- Related: [ADR-0277](0277-subsurface-video-underlay-with-primary-hole-punching.md), [ADR-0101](0101-dual-presentation-paths-and-conservative-kms-plane-allocation.md)
- Amended by: [ADR-0289](0289-frame-loop-lock-freedom-quiescent-chrome-and-underlay-fallthrough.md) — *Frame-loop lock freedom, quiescent chrome retention, and single-surface underlay fallthrough*

---

## Context and Problem Statement

A browser playing a video (`<video>` in a Wayland session, `mpv --vo=dmabuf-wayland`)
kept the compositor's render engine at 50–70 % of the GPU with nothing else on
screen. Two bypasses exist and neither was reachable:

- **Overlay offload** (ADR-0235) requires one topmost, single-surface, opaque
  toplevel. A browser puts video on a *subsurface* and draws controls, subtitles,
  and scrolling content above it in the parent. It is never a legal overlay
  candidate.
- **Video underlay** (ADR-0277) was designed for exactly that shape: the
  subsurface goes on a plane *below* Primary and Primary punches a transparent
  hole, so every composited pixel above the video is unchanged.

But `TESSERA_OVERLAY_OFFLOAD=1` gated both. Underlay was therefore off in every
default session — the one bypass built for video was unreachable unless the
operator also enabled an unrelated, still-unvalidated overlay path. The
backend even carried an `allows_underlay`-shaped policy bit that nothing read.

## Decision

**Overlay offload and video underlay are two policies with two defaults,
because they carry two different risks.**

1. `OverlayPlaneAllocation` carries `policy` (overlay, above Primary) **and**
   `underlay` (video, below Primary). They are set independently by
   `apply_plane_policy`.
2. `Host::set_overlay_offload_enabled` and `Host::set_underlay_offload_enabled`
   are separate entry points; `TESSERA_OVERLAY_OFFLOAD=1` still opts into the
   overlay hardware-validation path, and `TESSERA_UNDERLAY_OFFLOAD=0` is the
   escape hatch that turns the underlay off.
3. **Video underlay is on by default.** An underlay does not decide which pixels
   the compositor draws — it only decides that the video is not re-sampled into
   the compositor framebuffer. Every composited pixel above it is byte-identical
   to what composition produced, which is why it does not need the overlay
   validation gate. It is still proven per commit: the complete plane set,
   including Primary's alpha twin and a `zpos` strictly below Primary, passes one
   atomic `TEST_ONLY` before anything scans out.
4. `overlay_planes()` honours both bits. A plane is advertised when either policy
   admits it, and `underlay_zpos` is resolved only when the underlay policy is
   on, so the planner cannot see a hole-punching configuration it may not use.

Overlay offload stays behind its gate because its failure mode is different: it
puts client pixels *on top of* a composited Primary, so a wrong decision is a
wrong desktop. That gate is released only by the hardware acceptance runbook's
exit criteria.

## Consequences

### Positive
- A browser or player video can leave the composite path in a default session,
  which removes the per-frame 16F working-space round trip for the video region.
- The two bypasses can be validated, defaulted, and rolled back separately.
- The backend's underlay policy bit is now load-bearing rather than decorative.

### Negative / Trade-offs
- The underlay path is now exercised by default, so a driver whose `zpos` range
  or Primary alpha format misbehaves surfaces in ordinary sessions rather than
  only in a validation run. Mitigated by the per-commit `TEST_ONLY` and by the
  glass-veto rule: any backdrop-sampling body overlapping the candidate refuses
  the underlay, because a blur sampling a transparent hole would show black.
- Two policy bits and two environment variables are more surface than one. That
  is the cost of not conflating "changes what the desktop looks like" with
  "stops re-sampling a video".
