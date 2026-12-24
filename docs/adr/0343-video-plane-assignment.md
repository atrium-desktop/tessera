---
id: ADR-0343
title: "Surface-level video assignment and presentation evidence"
status: accepted
date: 2026-12-24
scope: [composite, platform, runtime, telemetry]
superseded_by: null
negative_knowledge: true
---

# 0343. Surface-level video assignment and presentation evidence

- Status: Accepted
- Date: 2026-12-24
- Amended by: [ADR-0346](0346-video-plane-visibility-and-commit.md) for video visibility and mixed commits.
- Extended by: [ADR-0344](0344-presentation-scenarios.md) — independent client, path and capture evidence.
- Amends [0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md) and [0236](0236-overlay-placement-is-a-pure-state-machine.md)
- Extends [0275](0275-yuv-overlay-offload-requires-a-sampleable-composition-fallback.md), [0291](0291-unified-per-output-plane-assignment-and-default-bypass.md) and [0329](0329-native-flight-recorder-and-intent-first-diagnostics.md)

## Context and Problem Statement

The browser can decode video, draw controls, then submit one RGB image or
several independent buffers. A compositor can only assign the buffers it
receives. GPU engine time identifies the submitting DRM client. It cannot
establish the decoder used by a particular player.

A fixed Primary at z=0 with auxiliary planes at z=1 and z=2 permits video
above Primary but cannot satisfy the lower plane requirement of
[0277](0277-subsurface-video-underlay-with-primary-hole-punching.md).
An empty rejection map was ambiguous because the planner can skip the
entire underlay pass. A second accounting gap classified successful
auxiliary-only commits as ordinary composition.

## Decision Outcome

| Owner | Decision and boundary |
| --- | --- |
| Wayland | Supply visible roots, children, their shared paint order, and committed color representation. Preserve the latter through closing frames. |
| Runtime | Observe scene state and cursor, resolve physical coordinates, collect per-output overlay intersections, submit plans and acknowledge successful commits. Damage and planning share the final client draw from the same stack. |
| Composite | Evaluate one ordered scene blocker, independent tier constraints and the existing per-output assignment. Compare placement identities once. Exclude only the selected draw, keeping siblings, parent and shadow anchors. |
| Platform | Resolve actual plane capabilities, KMS color values and fence requirements. Probe and import search for one complete match. The kernel has the final say on the atomic set. |
| Optics | Import planes and decode the signal before the RGB working-space transform. Composition cache identity includes explicit matrix and range. |
| Telemetry | Count inputs, successful submissions, inventory and rejection histories separately. The recorder carries window IDs and scene-local slots. It never needs a new PID or resource pointer for these observations. |

For a child above Primary, require the final draw in the combined SHM and
DMA-BUF order, a YUV buffer, full opacity, an unclipped target inside the
owning window and output, integral scale, normal output orientation and
a representable source. Require explicit compatible YUV metadata and
an eligible auxiliary plane. Reject transitions, competing client overlays,
visible shell content on the primary display, overlapping software cursor,
pixel modulation and global blockers. The global last-draw check is
conservative across outputs. Moving a sibling above video invalidates the
proof even if that sibling is transparent. Keep the existing single-root
and below-Primary policies as separate candidates.

For [INV-ARCH-126] a placement covers one surface. The multi-surface
exception applies only to this proven child. For [INV-ARCH-130] a new
buffer on the same surface preserves placement. A different surface at
the same rectangle changes the omitted draw and requires Primary damage.
An unsignaled acquire fence blocks only the current candidate. The planner
keeps that wait out of the persistent KMS rejection cache.
A successful auxiliary-only update contributes its actual role to the
submitted frame. A mixed frame has one summary path, with underlay taking
precedence over overlay. This summary does not measure GPU work.

## Rejected Alternatives & Negative Knowledge

- A second universal planner would duplicate OutputPlaneAssignment and
  PerOutputPlaneState. Keep the existing direct, above, below and composite
  tiers. Remove the parallel auxiliary state machine.
- Excluding the whole browser window after selecting a child loses the
  page background. Inferring video from cadence or the application name
  cannot prove its z-order. A flattened browser frame cannot be split here.
- Defer simultaneous video and transparent UI planes. The current model
  owns one auxiliary placement per output. A second one would require
  independently renderable UI, alpha and blending proofs, group rollback,
  bandwidth validation and independent release fences. Fixed zpos and
  advertised fourcc values alone establish none of these.
- Keep capture, stream and cursor submission constraints at the execution
  boundary where they differ from candidate eligibility. An output capture
  requires visible pixels in Primary. A window capture may instead need a
  render pass without permanently revoking a placement.
- A full client process inventory would expose credentials and add work on
  the frame thread. Join the existing window ID with window inspection.
  Scene slots change with the stack. They are unsuitable as durable IDs.

## Consequences

Use `tessera system frame-stats` for the discovered inventory per connector
and cumulative rejection history. Use `tessera -j diagnose direct-scanout
--duration 5` for `dmabuf_inputs` and `submitted_by_path`. An observation
can recur across plans, including failed attempts. It is neither a decode
count nor a per-window submission receipt. Check dropped events, then
compare paused, playing, controls-visible and fullscreen samples with the
same clip, output mode and scale. Verify the browser player's decoder and
sample per-client engine deltas over each matching interval.

Run the [isolated video comparison](../dev/guides/verification/presentation-scenarios.md)
with a matching compositor and shell build. It creates a silent local
H.264 test pattern, requires VA-API on both paths and prints JSON lines.
The two headless sessions exercise client DMA-BUF output and Vulkan
composition respectively. Read engine milliseconds against the reported
sample interval. Missing counters remain absent. The totals include
only DRM clients present at both endpoints and omit the separate shell
process. The experiment cannot measure physical plane promotion.

```sh
cargo build -p tessera -p tessera-shell-client -p tessera-settings -p tessera-tests --bins
target/debug/tessera-presentation mpv
```

Validate a mixed-backing child with a fixed-z output. Check the page and
shadows remain visible, a caption above video forces fallback, disappearing
video restores the underlying page and capture includes video. Repeat
with mismatched color properties, rejected atomic tests and a second
display carrying a popup. Verify no stale frames and no color jump.
A reduction in render time depends on the submitted surface tree.

The sibling Optics implementation advertises explicit representation through
Cargo links metadata. Builds using the older pinned dependency retain its
inferred matrix and limited range. Remove the compatibility branch when
the first release containing the new import API is pinned. No local path
or unpublished revision belongs in the production manifest.

### Interpreting physical flip intervals

A 30 fps client on a 120 Hz output can span four refresh cycles per frame.
The DRM sequence delta counts elapsed cycles. It cannot identify a missed
client deadline. A paused test page also produced a 707 ms interval on its
next update. Keep the existing diagnostic triggers for investigation and
report the commit-to-flip time paired with the longest interval when known.
Report the maximum cycle count separately because it may come from another
sample. Confirm a stall against client demand before attributing it to KMS.
