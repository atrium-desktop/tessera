---
id: ADR-0330
title: "Receiver-aware Miracast video policy"
status: accepted
date: 2026-12-19
scope: [desktop/settings, core/ipc, media/cast]
superseded_by: null
negative_knowledge: true
---

# 0330. Receiver-aware Miracast video policy

- Status: Accepted
- Date: 2026-12-19
- Extended by: [ADR-0331](0331-miracast-capture-backpressure.md)
- Amended by: [ADR-0333](0333-live-miracast-output-control.md) — live automatic budgets and confirmed history

## Context

A receiver can report a native timing absent from its masks. The RS 10 Ultra
advertised native 1080p60 but omitted the corresponding CEA bit. Its VESA
1600×900 at 60 Hz exceeds the advertised H.264 level. The first working
desktop stream still suffered long UDP stalls. Display refresh, negotiated
timing, sender throughput and rendered frames are separate measurements.

## Decision

- Settings owns intent. Store a default video policy and up to 64 complete
  receiver overrides. Apply edits on reconnect. Expose timing choices from
  recent negotiations and revalidate every saved choice against fresh evidence.
  Protocol 48 gates the new journal action under display write permission.
- The compositor resolves the device override. Cast daemon protocol 2
  carries that policy. Keep the last 32 receiver reports in daemon memory.
  A report identifies the negotiated encoder input and peak rate. It cannot
  establish decoder throughput.
- The WFD session intersects progressive CEA, VESA and HH modes within each
  codec descriptor using [WFD 2.1 tables 34–39](https://raw.githubusercontent.com/wiki/albfan/miraclecast/files/Wi-Fi_Display_Technical_Specification_v2.1_0.pdf#page=32).
  Preserve the observed Redmi A75 High/3.2 CEA-only 0x17380 compatibility
  case for 1080p30. Reject an empty intersection. Retain 720p30 as the
  fallback when capabilities are absent. A single M4 mode drives desktop
  scaling, encoder profile, frame rate and pacing.
- Auto prefers a valid native timing then progressive CEA 30 Hz. Quality
  maximizes pixels, motion maximizes frame rate then pixels, and low latency
  prefers the highest rate near 720p. Their initial peaks are 4, 8, 6 and
  3 Mbit/s respectively. An explicit timing wins when available.
- With automatic rate, after 300 frames, reduce the next peak by a quarter
  (integer floor, minimum 2) if either over-budget UDP sends or cumulative
  excess frame periods reach 1% of sent frames. Recover by 1 up to 8 after
  a clean sample. Scope this estimate to the receiver and priority. Manual
  peaks bypass adaptation. CLI runs have no cross-session history.

## Consequences and rejected alternatives

Restarting the encoder during playback risks discontinuities. Use a stable
session rate until the encoder supports seamless updates. UDP blocking is a
local pressure signal and cannot identify radio loss or decoder stalls.
Kestrel owns role, regulatory and channel selection. A forced band in the
display UI could promise an unavailable channel. Audio stays opt-in outside
the video action, preserving the microphone consent boundary. Both desktop
paths use hardware encoding, so a software encoder selector has no backing
implementation. Keep the fixed diagnostic pattern separate from desktop
performance validation.
