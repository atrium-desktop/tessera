---
id: ADR-0331
title: "Backpressure across compositor capture and Miracast delivery"
status: accepted
date: 2026-12-19
scope: [core/rendering, media/cast]
superseded_by: null
negative_knowledge: true
---

# 0331. Backpressure across compositor capture and Miracast delivery

- Status: Accepted
- Date: 2026-12-19
- Extends: [ADR-0330](0330-miracast-video-policy.md)
- Amended by: [ADR-0333](0333-live-miracast-output-control.md) — capture cadence, frame grants and receiver-gated sampling

## Context

Five synthetic motion streams stuttered on the RS 10 Ultra. All five could
enqueue every picture within budget. In the last run, repeated Wi-Fi Direct
Notice of Absence schedules tracked long increases in socket memory. The
[runbook](../dev/guides/runbooks/miracast.md) records the measurement limits.
Local capture can also accumulate stale work independently of the radio.

The WFD 2.1 [rate control rules](https://raw.githubusercontent.com/wiki/albfan/miraclecast/files/Wi-Fi_Display_Technical_Specification_v2.1_0.pdf#page=58)
and Table 41 describe optional frame skipping and explicit mode changes.
The negotiated RTP/UDP path has no per-picture presentation credit.
[RTCP reports](https://www.rfc-editor.org/rfc/rfc3550#section-6.4) describe
packet reception. The sink may omit them entirely.

## Decision

1. Keep every capture stream independent of local refresh and of other
   consumers. Physical captures preserve their cadence through up to half
   a period of wakeup jitter. Longer slips reset the anchor. After the
   first accounted miss on a pinned DMA-BUF slot, wait for its release.
   Continue servicing outstanding fences. Preserve damage and existing
   portal consent, suspension and revocation rules.
2. The media sender owns live encode demand. The DMA-BUF helper produces
   a bootstrap picture. Each subsequent byte `F` on its private stdin
   authorizes one length-prefixed H.264 picture. PipeWire can replace the
   pending raw buffer while the sender waits. A delayed encoder cannot
   satisfy this contract. Recordings retain their independent timer. The
   SHM fallback has a leaky raw queue and Annex B lookahead.
3. Use the selected codec's M3 latency and rate control fields for
   diagnostics. Treat zero latency as unknown. Keep M4 fixed throughout
   playback. A positive WFD maximum average throughput caps the desktop
   encoder peak conservatively. It cannot predict available airtime or
   bound the instantaneous muxed data rate. Retain receiver-specific
   next-session rate selection from ADR-0330.
4. Limit the RTP socket's requested send buffer to 125 ms of peak video
   bytes with a 16 KiB floor, only when this shrinks the inherited budget.
   Linux doubles the request for accounting. This is a memory budget.
   Before acquiring a picture wait for local POLLOUT. Preserve each
   in-progress packet across EAGAIN and move the remaining packet deadlines
   by the wait. Service RTSP, cancellation and timeout during both waits.
   Include admission in the existing over-budget and excess-period metrics.
5. Kestrel owns discovery, radio roles and channel selection. Do not
   disrupt the station link to tune a stream. Peer behaviour must be
   measured again on a new receiver.

## Consequences

Replacing raw input before encoding preserves H.264 references. Discarding
encoded inter pictures or parts of their TS packets could break subsequent
pictures. Enlarging the socket would hide stalls and increase the amount
of stale work. Backpressure bounds local work but cannot transmit during
a radio absence. A receiver may still freeze.

A future automatic refresh switch must check the selected M3 descriptor,
obtain M4 acceptance with format change timing and send an IDR at the
transition. Deliberate frame skipping also requires the receiver's
permission, gap limits, sequential frame numbers and PCR maintenance.
Neither capability bit is permission to discard arbitrary RTP packets.
