---
id: ADR-0335
title: "One live encoder contract and measured sender latency"
status: accepted
date: 2026-12-20
scope: [media/cast]
superseded_by: null
negative_knowledge: true
---

# 0335. One live encoder contract and measured sender latency

- Status: Accepted
- Date: 2026-12-20
- Amends: [ADR-0333](0333-live-miracast-output-control.md)

## Context

A second encoder clock on SHM fallback bypassed admission control and
required a separate learning rule. A slow import, a full UDP queue and
receiver loss require different actions. A session average hides stalls.

## Decision

The helper imports DMA-BUF with VA VPP or mapped RGB with explicit
layout checks, BT.709 conversion and upload into the same NV12 VA pool.
After bootstrap, each authorized picture returns one complete H.264
access unit. The private `--live-v2` grant encodes peak Mbit/s in bits
0–4 and sampling stride minus one in bits 5–6. Bit 7 is reserved.
The reply carries the applied peak and a repeat bit, a u64 monotonic
publication timestamp (dequeue if unavailable), then u32 pending,
import and encode durations in microseconds and a u32 byte length.
All multibyte fields use network order. Read the entire reply within
one absolute timeout. Reject truncated, oversized or unsolicited replies.

Trial a replacement encoder on the same surface. Require inline SPS,
PPS and IDR before committing. Retain the old encoder on rejection
and disable further automatic changes. The driver has no verified
in-place rate-change contract here. Recordings keep their own clock.
A desktop failure ends the request. Synthetic sources require explicit
selection.

Each session has one policy controller. Compare two-second windows of
socket wait, fresh RTCP loss and import plus encode time. A blocked
fraction of 5% or a loss fraction of at least 6/256 reduces the peak
first. Local processing overruns on at least three pictures and 10%
of samples reduce sampling alone. Allow strides 1–4 only within M3
skip permission and the 85 ms PCR budget. Keep M4 fixed. Forward
demand changes using [ADR-0334](0334-capture-stream-demand.md).
Respect manual caps and fixed timings. Require three clean windows
with 10% local processing headroom at the proposed faster interval
before recovering cadence, then peak under load. A missing report after
loss delays probing for six seconds unless fresh evidence clears it.

Set a constant PTS lead once per session. Reserve the longest planned
picture period plus the advertised decoder hint and 10 ms margin.
Use a floor of 250 ms for grouped AAC and default playback, 100 ms for
video-only low-latency mode. Count overruns separately for output
plus decoder reserve and for publication to last UDP enqueue over
three current periods. Keep bounded histograms and exact maxima.
Exclude repeats from raw age and import distributions.

## Consequences and verification

The budget is a scheduling policy. Local enqueue, RTP timestamps and
RTCP reception cannot establish actual display latency. Keep packet
dependencies intact during pressure. No second encoded FIFO or inferred
receiver presentation credits are needed. The hardware harness in the
[runbook](../dev/guides/runbooks/miracast.md) alternates GBM and mapped input
and decodes each transition. Virtual-time policy tests cover missing,
duplicate and wrapped reports, independent sessions and recovery.
