---
id: ADR-0345
title: "A shared test runtime for presentation scenarios"
status: accepted
date: 2026-12-24
scope: [tests, wayland, presentation, telemetry]
superseded_by: null
negative_knowledge: true
---

# 0345. A shared test runtime for presentation scenarios

- Status: Accepted
- Date: 2026-12-24
- Note: The runner uses fixed-duration pacing with scanout and app_frame facets. Browser counters, recorder events and engine deltas each retain their own interval. See the [measurement guide](../dev/guides/verification/presentation-scenarios.md).
- Amends: [ADR-0344](0344-presentation-scenarios.md) for orchestration, capture and verification.

## Context and Problem Statement

The synthetic producer, mpv and Chrome need comparable evidence. Separate
drivers independently chose the session, interval boundaries, handling of
trace loss and interpretation of engine counters. The damage and video
producers also implemented similar control loops. A change to either loop
could alter the meaning of a pause or a commit count in one workload.

## Decision Drivers

Keep the default case reproducible with the native desktop stack. Keep
client-specific assertions close to the client. Preserve the independent
Wayland pacing suite and ordinary IPC authorization on live desktops.

## Decision Outcome

The native feature of tessera-tests builds one tessera-presentation
executable. It owns the timeline and evidence. Invoke the executable
directly for every mode. No production crate depends on the runner.

| Owner | Responsibility |
| --- | --- |
| common/driver | Desktop startup, isolated bus, process lifetime, bounded commands and typed IPC |
| presentation/session | Select an owned or borrowed desktop, validate geometry and dispatch queries |
| fixtures/action and fixtures/controlled | Request bytes, pacing deadlines, serial and roundtrip acknowledgement |
| fixtures/scene and fixtures/presentation | Damage and video buffer lifetimes, surface trees, commits and checkpoint feedback |
| presentation/synthetic and presentation/pixels | Transitions, expected input and path, independent SDR pixel checks |
| presentation/media | External client setup, playback readiness and progress checks |
| presentation/observe | Measurement boundaries, trace validity, counter deltas and versioned JSON Lines |
| presentation/acceptance | Optional prerequisites, power configuration and final process verdict |

### Acceptance scope

Keep contract tests and native headless scenarios in the existing workspace
CI job. Add a physical check when a change depends on KMS, planes or flip
timing. Add an application comparison only for a claim about that client.
A successful measurement certifies the requested checks. Performance and
energy claims still need matched controls and comparable samples.

Reuse the DRM profile of DesktopDriver on an explicitly selected active
text login. The session manager and operator retain control of VT changes.
The runner starts and shuts down its own compositor. It never performs an
implicit hardware fallback. A borrowed desktop retains its own policy.

Emit the final verdict after session cleanup. Only PASS exits successfully.
FAIL covers broken contracts. SKIP requires evidence of an absent optional
prerequisite. INCONCLUSIVE identifies incomplete intervals or changed
measurement conditions. A missing terminal verdict invalidates the run.
Invalid engine counters invalidate only that process's engine comparison.
They cannot erase independent pixel or submission evidence.

### Invariants & Behavioral Boundaries

- Native presentation regressions use generated surfaces and require no
  external media applications. The root, inset child, transparent root with
  full-size child and cropped child are client inputs. Chromium candidate
  selection and hardware decode remain optional application observations.
  Browser probes record the reported version and launcher. No application
  ID or developer installation path defines success for the native suite.
- A private desktop uses DesktopDriver with a private bus. A borrowed
  desktop requires both endpoints and uses the existing authorized CLI.
  Only the owner may quit the desktop. Diagnostics use the same CLI
  trigger and collection logic in both cases.
- The fixture acknowledges a control request after a Wayland roundtrip.
  Serial reads do not advance the stream. Mutable damage buffers respect
  release. Immutable pictures can be reused. The callback pacing probe
  remains independent because its clock is the compositor callback.
- A roundtrip alone cannot establish that a frame was sampled. The video
  fixture waits for `wp_presentation` feedback on mapping, playback start,
  pause and remapping. Pause observes the last submitted buffer without
  advancing the stream. Removal observes the parent. Discarded checkpoints
  fail. Streaming frames never wait for presentation. On DRM, the receipt identifies the flip
  that completed this submission. Software outputs certify sampling only.
  See [ADR-0196](0196-compositor-side-presentation-time-feedback.md).
- A mapped window can outlive its opening transition while a separate
  panel is still animating. Bench records a stationary mapped interval
  before playback and checks the producer serial at both ends. Retain that
  observation even if the compositor submits no frames. Never infer
  quiescence from a window transition or a rolling IPC counter.
- Test mode reads captured images in the runner through tessera-image.
  Expected samples derive from geometry and serial. A capture may force
  composition, so it runs once per checkpoint outside the path measurement.
- A change of compositor or inconsistent submission counts fails the run.
  Lost recorder events make the run inconclusive. No later interval can replace a failed observation.
  Missing engine evidence stays absent. The adapter checks progress in
  its own units. A paused browser can legitimately submit zero frames.

## Consequences

One executable now requires the native test build even for optional
media runs. The lightweight window-pacing feature keeps its existing
dependency boundary. Consumers of the earlier unversioned output must
read the common envelope and adapter details described in the guide.

## Rejected Alternatives & Negative Knowledge

- Sharing a Python helper would still duplicate IPC and image handling
  already available to native tests. A second capture-reader process
  added another wire format and startup cost per checkpoint.
- Retrying stale pixels or incomplete traces can conceal intermittent
  faults and bias performance comparisons. Explicit repetitions keep
  individual observations identifiable.
- A generic scenario language or plugin registry would need abstractions
  for unlike clocks, pixel checks and browser state. Ordinary functions
  and a fixed timeline cover the existing clients.
- A separate acceptance service, host-specific trace parser or browser CI
  matrix would duplicate the native runner or bind the gate to one machine.
  Keep privileged energy sampling independent. Export monotonic endpoints
  to join traces offline. Diagnostic tracing changes the measured workload.
- A production test endpoint would alter the authority boundary. An
  isolated test configuration and the regular CLI already cover both
  ownership models.

## Verification

Runner unit tests cover pair selection, malformed options, counter aliases,
pixel mismatches and input identity. Native E2E exercises both ownership
models and queries a borrowed desktop after the demo exits. See the
[presentation guide](../dev/guides/verification/presentation-scenarios.md).
