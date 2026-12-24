---
id: ADR-0333
title: "Per-output cadence and live Miracast rate control"
status: accepted
date: 2026-12-20
scope: [core/rendering, media/cast]
superseded_by: null
negative_knowledge: true
---

# 0333. Per-output cadence and live Miracast rate control

- Status: Accepted
- Date: 2026-12-20
- Amends: [ADR-0330](0330-miracast-video-policy.md)
- Amends: [ADR-0331](0331-miracast-capture-backpressure.md)
- Amended by: [ADR-0334](0334-capture-stream-demand.md) — In-place demand changes for capture streams
- Amended by: [ADR-0335](0335-live-capture-feedback.md) — One live encoder contract and measured sender latency

## Context and Problem Statement

With a 30 Hz receiver and a 120 Hz local desktop, the portal previously
requested 60 captures per second even after consumer fixation. A long
session also had to wait for a reconnect before learning from blocked
sends. The RS 10 Ultra's recorded descriptor has no skip permission.
Synthetic motion also stuttered. A capture improvement alone therefore
cannot establish a fix for that receiver.

## Decision Outcome

1. Keep the normal ScreenCast grant. The pull helper requests a fixed
   PipeWire fraction for the M4 cadence. Atrium forwards the fixated rate
   to the existing stream cap, rounding fractional rates up and limiting
   them to 60. The initial discovery stream uses 60 until fixation. A
   change of transport and cap needs a single restart under the existing
   grant. Geometry restarts retain that cap. Each compositor stream keeps
   its own clock, damage and buffer ownership.
2. The media loop feeds each live encoder's own `LiveRate`. Use two-second
   windows of admission plus UDP enqueue time and fresh RTCP loss reports
   for this source. Ignore duplicate and reordered extended sequences.
   Reduce the peak to three quarters, rounded down to whole Mbit/s with
   a minimum of one, at 5% socket time or loss of at least 6/256.
   After three consecutive windows below 1% socket time with no observed
   loss, restore cadence first. Increase the peak by one only when video
   used at least half the peak in each clean window. Respect the receiver
   throughput ceiling and the automatic maximum of 8 Mbit/s. These
   thresholds are tuning policy. Missing RTCP leaves only local evidence.
3. Preserve M4 resolution, nominal timing and profile. At the floor, one
   more congested window can double the encode interval only for an
   automatic timing with selected M3 skip permission. Respect the maximum
   gap and plan for at most 85 ms between PCR-bearing pictures. Skip
   before encoding. Keep PTS, PCR and RTP on the monotonic clock. The
   portal keeps the negotiated production ceiling during transient skips
   so that recovery can pull the newest buffer without relinking PipeWire.
   A manual peak disables adaptation. An explicit timing prevents skips.
4. The private `--pull-mbps` helper protocol replaces the single letter
   grant. One byte requests one picture at 1–20 Mbit/s. Every response,
   including the bootstrap picture, carries the applied peak byte, a
   big-endian 32-bit length and one Annex B access unit. On change, trial
   a fresh encoder against the current VA surface and switch at a
   synchronous key picture with inline headers. On failure, encode with
   the existing reference chain and disable further switches. Recordings
   retain their separate timer and raw output.
5. After 300 pictures, remember the confirmed automatic peak by receiver
   and priority. Revalidate against the next handshake. The SHM fallback
   retains its fixed encoder and next-session adjustment. Exclude test
   patterns and manual peaks from learning.

## Consequences and rejected alternatives

Reopening the encoder costs an IDR and transient hardware resources.
Changing an already open codec's bitrate field alone gives no assurance
the driver applied it. Skipping compressed references corrupts later
pictures. Renegotiating the display mode on each pressure sample would
also require explicit receiver acceptance and format change timing.
A sender cannot infer display completion from RTP delivery, decoder
latency hints or RTCP reports. A radio absence can exceed any planned
gap. The receiver remains the authority on observed presentation.

## Verification

The compositor tests drive simultaneous 30 and 60 fps streams on a
120 Hz clock. Portal tests use a private PipeWire daemon and an independent
compositor fixture. The caster tests cover loss, stale reports, recovery,
caps, rejected changes and an RTCP loopback. The [runbook](../dev/guides/runbooks/miracast.md)
includes a VA-API decode test and the remaining receiver checks.
