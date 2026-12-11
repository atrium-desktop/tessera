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
parsing, video startup, initial media texture preparation and retired media
cleanup. The worker holds a reference to the rendering device and transfers
exclusive ownership of the sampled images with the prepared scene. On a DRM
device that supports linear BGRA sampling, it writes the initial pixels into
a mapped DMA-BUF, completes the CPU write and imports it for sampling. The
managed texture upload remains available on other devices. The worker wakes
the compositor through the existing eventfd after publishing each result.

The compositor admits requests, checks live session state, and owns GPU
activation. It keeps the current scene until the replacement's sampled
images and surface-dependent model resources are ready. Failed activation or preparation leaves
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
outside the running frame loop. Initial managed Vulkan allocations can still
delay another submission on the same GPU. The CPU-populated linear import
avoids that first-use allocation stall on the tested i915 device. Model
meshes and materials still have a render-thread activation cost. The
`tessera::wallpaper` trace records both worker upload and frame-thread
installation on the monotonic clock. The compositor watchdog reports stalls in the
pre-render iteration. Video publication and playback share GPU bandwidth
with the rest of the desktop.

Using a worker preserves the shared device and scene effects, including
wallpaper parallax and backdrop sampling. A separate wallpaper client would
introduce buffer transport and additional coordination with the compositor.
The ffmpeg subprocess retains its existing decoder boundary.
