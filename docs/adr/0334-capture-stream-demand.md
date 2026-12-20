---
id: ADR-0334
title: "In-place demand changes for capture streams"
status: accepted
date: 2026-12-20
scope: [core/rendering, core/ipc]
superseded_by: null
negative_knowledge: true
---

# 0334. In-place demand changes for capture streams

- Status: Accepted
- Date: 2026-12-20
- Amends: [ADR-0333](0333-live-miracast-output-control.md)

## Context

A PipeWire consumer can pause or change its sampling interval independently
of the display. Rebuilding the stream on every change destroys slot
ownership and forces another descriptor exchange. A fixed producer can
keep waking the display after the consumer stops reading.

## Decision

Tessera IPC 49 adds `StreamOutputPace` on the existing connection.
The server checks the current capture scope for the original target,
lease, control grant, unlocked session and stream owner. The render loop
applies the change through its control queue. Zero suspends new captures.
1–240 fps sets a ceiling. Repeated requests are idempotent. Resume
invalidates incremental damage and makes a fresh frame due. A geometry
freeze, pending readback, pinned slot or outstanding GPU fence keeps its
own lifecycle. Slot indices, counters and the stream ID survive.

Atrium owns the mapping from PipeWire state and fixated rate to capture
demand. It rounds fractional rates up within its 60 fps ceiling. It
remembers the cap while paused and preserves pause across transport and
geometry changes. The event callback consumes one ready message at a
time. Waiting for another frame after a pause acknowledgement can prevent
the callback that resumes the stream from running. Before IPC 49, a
changed cap requires a restart and pause suppression is unavailable.

## Consequences

Keep the bounded compositor ring, the newest pending raw picture and a
single encode grant. A pacing change does not need a new buffer count,
geometry or damage policy. A genuine memory-layout change can still
require a new pool. PipeWire can renegotiate its own buffers. A ceiling
does not guarantee a fresh picture on every tick. Miracast receiver
capabilities and network policy stay outside the compositor.

## Verification

Exercise a minute of 120 Hz ticks at 24, 25, 30, 50 and 60 fps, stall
and release pinned slots, pause twice, resume and check geometry freezes.
Test foreign connections and pre-49 clients. Atrium uses a private
PipeWire graph and an independent wire fixture to switch 30 to 15 fps,
then verifies frame delivery and slot release on the original stream.
