---
id: ADR-0320
title: "Workspace sound timing and persistent sound preferences"
status: accepted
date: 2026-12-16
scope: audio, compositor, settings, protocol
superseded_by: null
negative_knowledge: true
---

# 0320. Workspace sound timing and persistent sound preferences

- Status: Accepted
- Date: 2026-12-16

## Context

[ADR-0318](0318-semantic-session-feedback-and-native-playback.md) covers
immediate feedback. A workspace slide offers a bounded visual timeline and
a real cancellation case when the user reverses direction. A sound on every
switch would also disclose background activity. This decision amends the
earlier deferral of motion cues with one explicitly enabled category.

## Decision

- `[INV-AUDIO-13]` A submitted scene frame can arm a cue once per slide
  origin. A cursor-only update, a retry and a no-damage tick cannot arm it.
  The rendered slide provides its monotonic origin, duration and output.
  Reduced motion removes the slide and therefore its cue. A new slide
  replaces the previous playback ticket. Dropping a ticket cancels its
  remaining samples independently of other voices. Audio already handed
  to the server may finish. The policy follows visible motion regardless
  of what requested the workspace change.
- `[INV-AUDIO-14]` The target is the first predicted refresh at or after
  40% of the timeline. The quintic ease-out has covered about 92% of
  the distance at this point. A recent monotonic DRM flip on that output
  provides the phase. Without a sample in the last four periods, add one
  estimated refresh to the animation marker. The worker primes the stream
  ahead of the target, subtracts elapsed graph time from the PipeWire delay
  and accounts for queued and buffered stream frames. The callback pads
  silence up to the onset inside a buffer. Without timing data it uses
  zero compensation. A predicted onset over 32 ms late is discarded.
  Subsequent buffers remain contiguous. No presentation path waits for
  playback. This estimates perceived timing. VRR, nested display queues,
  wireless outputs and unreported hardware latency can shift actual onset.
- `[INV-AUDIO-15]` The shared sound settings type defines the defaults and
  validates gain for TOML and IPC. Protocol 44 adds `SetSounds` and
  `WriteSettingsSounds`. An older snapshot defaults the field. Old peers
  cannot issue the new action. Older connections receive scopes, grant
  lists and journal entries filtered to omit the new capability and tagged
  action. The existing session capability, scoped
  policy, revision check, audit and atomic configuration worker govern
  the edit. Hardware output authority stays separate. The UI coalesces
  gain drags and sends the final value on release. A successful ordinary
  theme or gain change requests a sample through the same policy as live
  effects. Disabled effects, zero volume and Do Not Disturb apply.

## Alternatives and consequences

Starting sound at command receipt cannot account for unrendered transitions.
Waiting for a flip at the chosen marker would add the whole output delay.
A hardware trigger shared with the display would require a backend contract
that nested compositors and ordinary speakers cannot provide. Predicting a
nearby refresh and cancelling interrupted cues keeps the renderer independent
and provides a measurable software target.

A playback button backed by arbitrary file paths would expand the compositor
interface and resource budget. Automatic previews reuse the built-in bank.
The native backend now requires PipeWire 0.3.50 for resampler timing.

## Verification

Use the audio mixer tests for sample offsets and cancellation, the compositor
tests for phase selection, the Settings tests for both locales and the IPC
integration tests for scoped edits and version rejection. Run
`dbus-run-session -- bash crates/tessera-audio/tests/playback.sh` for virtual
sink onset spacing, silence following cancellation, gain and recovery.
Physical panel and speaker alignment requires an external measurement.
