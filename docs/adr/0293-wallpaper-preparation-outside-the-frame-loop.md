---
id: ADR-0293
title: "Wallpaper Preparation Outside the Frame Loop"
status: accepted
date: 2026-12-07
scope: core/rendering
superseded_by: null
negative_knowledge: true
---

# 0293. Wallpaper Preparation Outside the Frame Loop

- Status: Accepted
- Date: 2026-12-07

## Context

Wallpaper changes used to load files and decode content on the compositor
thread. Starting an ffmpeg reader still required the frame loop to wait for its
first frame. Replacing a video also joined its reader on the same thread. The
wallpaper is decorative and the current scene can keep rendering throughout
these operations.

## Decision

One session worker prepares wallpapers for startup, live configuration, and
the Wallpaper portal. It owns file access, still and parallax decoding, glTF
parsing, video startup, and retired media cleanup. Prepared content has no
device handles. The worker wakes the compositor through the existing eventfd
after publishing each result.

The compositor admits requests, checks live session state, and owns GPU
activation. It keeps the current scene until it has created the replacement's
initial textures and model resources. Failed activation or preparation leaves
the current scene in place. Startup uses the desktop's configured clear color
until the first wallpaper can be installed.

The loader handles one active job and one latest pending request. An admitted
replacement supersedes older work and interrupts a video first-frame wait.
A bounded IPC ingress limits per-iteration work. The portal receives a
decode-and-install receipt, with explicit errors for supersession, timeout,
lock state, and queue saturation. IPC requests expire before they can install
a wallpaper. Configuration and environment overrides keep their existing
source selection roles.

Playback consumes the most recent available video frame with a nonblocking
slot check. During a producer delay the compositor continues drawing the
previous frame. The compositor releases GPU resources on their owner thread
and hands CPU media and the decoder to the worker for retirement.

## Consequences

The wall-clock cost of file I/O, CPU parsing, decode, and decoder shutdown is
outside the running frame loop. GPU activation still has a render-thread cost
for staging textures, meshes, and materials. Debug timings distinguish this
cost from preparation. The compositor watchdog also reports stalls in the
pre-render iteration. Video publication and playback share GPU bandwidth
with the rest of the desktop.

Using a worker preserves the shared device and scene effects, including
wallpaper parallax and backdrop sampling. A separate wallpaper client would
introduce buffer transport and additional coordination with the compositor.
The ffmpeg subprocess retains its existing decoder boundary.
