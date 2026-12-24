---
id: ADR-0344
title: "Presentation scenarios across client, compositor and display"
status: accepted
date: 2026-12-24
scope: [tests, wayland, presentation, telemetry]
superseded_by: null
negative_knowledge: true
---

# 0344. Presentation scenarios across client, compositor and display

- Status: Accepted
- Date: 2026-12-24
- Extends: [ADR-0343](0343-video-plane-assignment.md) with independently observed presentation tests.
- Amended by: [ADR-0345](0345-presentation-test-runtime.md) for orchestration, capture and verification.

## Context and Problem Statement

Two players using the same decoder can submit different Wayland trees. On
the same panel, Chrome delivered a single RGB root in both windowed and
fullscreen playback, yet only the latter reached direct scanout. A player
upgrade can therefore change the test input without changing Tessera.
Capturing the output can itself force composition. A single screenshot
cannot prove which plane displayed a frame.

## Decision Drivers

- Change the client input independently of the decoder and media source.
- Exercise the production Wayland, rendering and diagnostic boundaries.
- Preserve the distinction between policy eligibility, actual submissions
  and the contents returned by capture.
- Keep the default regression independent of a physical seat.

## Decision Outcome

The test package owns a procedural producer in the existing Wayland pace
fixture. Only the native test feature adds the DRM allocator and capture
reader. The producer creates immutable SHM or linear PRIME pictures,
commits synchronized children through their parent and waits for presentation
feedback at checkpoints. It has no access to the planner. The native runner
owns the timeline, decodes captures through `tessera-image` and checks them
against its own reference. See [ADR-0345](0345-presentation-test-runtime.md).

The same transitions run in test, demo and benchmark modes. The driver
reads the flight recorder during playback. Test mode pauses before pixel
readback. Demo and benchmark modes keep playback running across changes
to the controls. Neither draws diagnostics onto the output under test.
The benchmark records actual intervals, producer commits, submissions and
per-device engine deltas. Buffer preparation happens before measurement.

### Invariants & Behavioral Boundaries

- The producer uses regular client protocols. No production branch recognizes
  this fixture or overrides a hardware decision.
- The driver verifies the sole window, role, format and output geometry.
  Input observations can repeat. Only submission counts must balance.
  Any lost recorder event invalidates the run.
  Missing engine counters remain absent.
- Policy tests supply hardware and scene facts through the public planner
  interface. Fault injection stays there. A successful plan cannot establish
  KMS acceptance. A physical claim requires an explicit test session and
  observed submissions on that output.
- Optics owns conversion and sampling. Its precision tests remain the
  reference for YCbCr math. The scene checks the entire path from a
  tagged Wayland buffer to captured pixels.

## Consequences

All four surface layouts run with SHM in native headless E2E. The extended matrix
uses 16 rows to cover every pair of format, layout, refresh-independent
producer rate and window mode. The four formats crossed with four rates
already require 16 rows. This leaves higher-order interactions for
targeted regression cases. Repeat an individual case with one changed
argument for causal comparisons.

The live driver currently requires a single untransformed output. The
frame-level path summary cannot attribute a commit to one window on a
busy multi-output desktop. Multi-output ownership and transient fence,
capture, mapping, cursor and rejection cases run against the planner.
Actual release timing, driver rejection, capture during recording, HDR
precision, browser decoding and energy consumption require separate
evidence.

## Rejected Alternatives & Negative Knowledge

- Media playback as the default fixture ties correctness to codecs,
  sandbox behavior and client policy. Keep external playback for
  application compatibility and decoder measurements.
- A simulated KMS success path inside the compositor would allow a mock
  driver verdict to escape as a hardware result. Controlled facts suffice
  to test the existing state machine.
- A separate scene language and runtime would duplicate validation and
  scheduling. Typed cases and one ordered timeline cover the current
  scenarios. Introduce another representation only when it has a consumer.
- Exhaustive combinations grow multiplicatively. Pair coverage is checked
  mechanically and retains the fast default. Interactive demos use the
  same executable and input contract as automated tests.

## Verification

See [Presentation scenarios](../dev/guides/verification/presentation-scenarios.md).
The E2E test `synchronized_video_and_controls_survive_capture_and_remapping`
runs the headless timeline. The integration test
`video_plane_fallback_and_recovery_are_local_to_the_affected_output` checks
repaint and recovery on one output while another retains its assignment.
The native runner unit tests verify pair coverage and inject
wrong pixels, incomplete traces and mismatched surface observations.
