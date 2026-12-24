---
id: ADR-0346
title: "Video plane visibility and atomic commit ownership"
status: accepted
date: 2026-12-24
scope: [composite, runtime, shell, wayland, platform]
superseded_by: null
negative_knowledge: true
---

# 0346. Video plane visibility and atomic commit ownership

- Status: Accepted
- Date: 2026-12-24
- Amends: [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md) and [ADR-0343](0343-video-plane-assignment.md).

## Context and Problem Statement

A mapped panel on the primary output blocked even a distant NV12 child.
After narrowing the visibility check, successful mixed commits repeatedly
reactivated the same plane. Publishing a rendered Primary alone erased
the placement submitted alongside it and invalidated Primary damage.

## Decision Drivers

Preserve stacking, backdrop sampling and conservative fallback. Allow a
stable auxiliary placement to reuse an unchanged Primary across frames.

## Decision Outcome

Wayland supplies the visible panel clip. Shell tests each painted region
separately. Runtime checks the video target against both and consults
the output backdrop plan for material sampling beyond painted pixels.
The presentation state records the auxiliary placement carried by each
successful Primary commit, including its above or below role.

### Invariants & Behavioral Boundaries

- Unknown panel coverage blocks the owning output. Protocol overlays retain
  output scope. Direct scanout still needs output-wide clearance.
- A Primary-only commit clears that output's placement. A mixed commit
  retains it only on the matching connector. Rejected commits cannot
  publish a new successful placement.
- An Overlay path count alone cannot establish Primary reuse.

## Consequences

### Positive

Disjoint decorations can remain on Primary during video playback.
Both presentation paths use the same state transition.

### Negative / Trade-offs

Conservative clips and protocol overlays can still reject candidates.
Tracing placement, submission and physical flips adds diagnostic overhead.

## Rejected Alternatives & Negative Knowledge

### Alternative A (Rejected)

Collapsing all decorations to a bounding rectangle hides gaps between
them. Ignoring the panel entirely risks covering it or sampling stale
pixels. Retaining every proposed placement unconditionally would also
leave stale ownership after a successful Primary-only fallback.

## Verification

Exercise disjoint and intersecting chrome, unknown coverage, independent
outputs and both auxiliary roles in unit tests. Follow the
[physical presentation guide](../dev/guides/verification/presentation-scenarios.md)
to check clear, opaque, alpha and restored phases, activation counts,
Primary submissions and DRM engine deltas.
