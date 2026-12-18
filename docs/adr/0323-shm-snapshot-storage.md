---
id: ADR-0323
title: "Retain mutable SHM snapshots in renderer-provided storage"
status: accepted
date: 2026-12-16
scope: wayland, compositor, primitives
superseded_by: null
negative_knowledge: true
---

# 0323. Retain mutable SHM snapshots in renderer-provided storage

- Status: Accepted
- Date: 2026-12-16
- Amended by: [ADR-0324](0324-page-flip-receipts-over-crtc-out-fences-and-direct-scanout-geometry.md) — pairs retained snapshots with Optics ADR-0209 (`HOST_CACHED` `UploadBuffer` + explicit flush) and adds `>= 16 ms` slow-repair warnings plus split watchdog attribution.

## Context and Problem Statement

A surface commit needs stable bytes after the client reuses its buffer.
When many visible clients repaint entire windows, copying the retained
snapshot again into staging consumes part of each 8.33 ms display period.
Layout and animation changes cannot remove that work.

## Decision Drivers

Preserve buffer release semantics, damage outside the updated area and
read access for other consumers. Keep GPU ownership out of the protocol
implementation. Bound retained upload storage independently of window count.

## Considered Options

1. Keep a private vector and pack staging on every upload.
2. Delay client release until presentation completes.
3. Let the renderer lend writable storage for retained snapshots.

## Decision Outcome

Choose option 3. Wayland validates and copies the commit while the SHM
access guard is active. The shared pixel view identifies one backing store.
The compositor supplies the optional allocator and knows how to upload
its own storage. Optics protects pending reads until fence retirement.

Start in ordinary memory. Promote a same-size full repair above the early
upload budget of 256 KiB, with at most 64 MiB of live snapshot payload
per allocator. Both sizes are tuning choices. Reuse writable storage for
full or partial repairs. If busy, a full repair can replace the entire
snapshot. A partial repair preserves untouched bytes in private memory.
CPU storage also handles allocation failure and unsupported renderers.

Classify a commit once for both storage selection and copying. When one
clipped buffer rectangle or one mapped surface rectangle covers the full
buffer, copy the full snapshot once and omit the redundant rectangles.
Keep the original commit damage for diagnostics and later damage tracking.
An entire cropped viewport can still be a partial buffer repair. Compute
exclusive rectangle edges in wider integers before clipping so a maximal
damage size with a nonzero origin cannot wrap.

For a packed full XRGB repair on x86-64 with runtime AVX2 support, allow
the compiler to vectorize the same alpha normalization over the validated
image extent. The row path remains authoritative for padding and partial
damage. Neither path reads client bytes after the SHM access guard ends.

## Rejected Alternatives & Negative Knowledge

Delaying release ties client progress to the compositor and cannot ensure
safe access to mutable client memory. Waiting for a GPU read inside a
commit blocks unrelated clients. Promoting partial repairs would require
copying the old snapshot even when very few bytes change.

## Consequences

The live payload budget excludes driver alignment, pending transfers and
the idle staging cache. Busy partial repairs can still incur a full read.
Measure full and partial damage separately and check client submission
rates alongside DRM sequence gaps. A missed refresh alone cannot identify
which stage ran late.
