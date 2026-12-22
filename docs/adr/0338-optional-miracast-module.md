---
id: ADR-0338
title: "Optional compile-time Miracast module"
status: accepted
date: 2026-12-22
scope: [casting, runtime, shell/control_center, settings, packaging]
superseded_by: null
negative_knowledge: true
---

# 0338. Optional compile-time Miracast module

- Status: Accepted
- Date: 2026-12-22
- Deciders: Tessera Maintainers
- Amends: [ADR-0188](0188-out-of-process-casting-and-discovery-service.md), [ADR-0192](0192-first-party-miracast-caster.md), [ADR-0311](0311-functional-data-tree-crate-owned-assets-and-declarative-destdir-install.md)

---

## Context and Problem Statement

Miracast (Wi-Fi Display over Wi-Fi Direct P2P) is effectively stagnant in the
desktop ecosystem. Hardware and driver P2P behavior remains fragmented, sink
implementations vary widely in RTSP/MPEG-2 TS quirks, and modern wireless
display and remote-desktop workflows have moved to IP-layer protocols and
general PipeWire ScreenCast pipelines. Continuing to invest default build,
runtime, UI, and maintenance budget into Miracast yields diminishing returns.

At the same time, the protocol-neutral boundary work motivated by casting has
already landed cleanly in Tessera core:

- Session-scoped virtual outputs and offscreen frame streams ([ADR-0186](0186-session-scoped-virtual-extend-outputs-and-offscreen-output-streaming.md)).
- Bounded capture backpressure and in-place capture stream demand control ([ADR-0331](0331-miracast-capture-backpressure.md), [ADR-0334](0334-capture-stream-demand.md)).
- Out-of-process neutral cast vocabulary in `tessera-desktop` and `[cast]`
  configuration schema in `tessera-config` ([ADR-0188](0188-out-of-process-casting-and-discovery-service.md)).
- Persisted ScreenCast portal permission management in Settings ([ADR-0328](0328-tiered-screencast-persistence-and-revocation.md)).

Keeping `tessera-cast` and `tessera-cast-capture` unconditionally linked into
the compositor, included in default workspace members, staged by default
installs, and surfaced as permanent UI tiles imposes compile-time, native
library (`libva`, `libavcodec`, `libavutil`), and UX overhead on every build
even when Miracast is not wanted.

## Decision Drivers

- Default Tessera builds and installs must not compile, link, or require
  `tessera-cast`, `tessera-cast-capture`, or their VA-API/FFmpeg build
  dependencies.
- All protocol-neutral compositor boundary investments (virtual outputs,
  capture backpressure, in-place demand pacing, neutral IPC/config schemas)
  must remain intact and first-class in core.
- Users of default builds must not see dead Miracast buttons or empty Miracast
  settings pages.
- Opting back into Miracast at compile time must remain clean and verified,
  without forking the IPC protocol or configuration format.

## Considered Options

1. **Make Miracast an opt-in compile-time module (`miracast` Cargo feature)
   and exclude `tessera-cast` / `tessera-cast-capture` from default builds and
   default installs.**
2. **Delete `tessera-cast` and `tessera-cast-capture` immediately.**
3. **Keep `tessera-cast` unconditionally compiled and only hide UI at runtime.**

## Decision Outcome

Chosen option: **Option 1**, because it removes Miracast from the default
dependency graph, build surface, runtime footprint, and UI while preserving the
core protocol-neutral boundary and keeping the frozen Miracast crates buildable
on explicit opt-in.

### Architectural Changes

1. **Compositor (`tessera`)**:
   - `tessera-cast` is an optional dependency behind the `miracast` feature
     (disabled by default).
   - All `tessera_cast` imports are encapsulated inside
     `crates/tessera/src/casting.rs`. When `miracast` is disabled, `CastHandle`
     is a zero-cost stub that spawns no background thread or `tessera-castd`
     process and leaves `CastServiceState::Unavailable`.
   - `cargo xtask check-boundaries` enforces that `tessera-cast` may never be a
     non-optional dependency of any workspace crate.
2. **Settings (`tessera-settings`)**:
   - `CastModule` (Miracast receiver video preferences) is gated behind the
     `miracast` Cargo feature (disabled by default) so default builds do not
     register an inert Cast settings page.
3. **Control Center (`tessera-shell`)**:
   - Per `[INV-ARCH-80]`, the Cast quick-toggle tile is rendered only when
     casting is actually available or active (`status.cast.service == Available`,
     `status.cast.is_casting()`, `status.cast_streams > 0`, or
     `status.virtual_displays > 0`). When hidden, the second row of the toggle
     grid distributes the remaining three switches evenly across the 12-column
     grid.
4. **Workspace, Tests, Packaging, and Dev Launchers**:
   - `crates/tessera-cast` and `crates/tessera-cast-capture` remain workspace
     members (so `-p tessera-cast -p tessera-cast-capture` works on demand) but
     are removed from `default-members` in the root `Cargo.toml`.
   - `tessera-tests` gates the Miracast integration/E2E suites behind its own
     `miracast` feature rather than `native`.
   - `scripts/lib/build.py` omits `tessera-cast` and `tessera-cast-capture`
     from default session builds.
   - `xtask install` defaults to the `core` and `agent` components when
     `--component` is omitted; `casting` is staged only when explicitly
     requested (`--component casting` or `--component all`).

### Invariants & Behavioral Boundaries

- `[INV-ARCH-190] Optional-Only Miracast Dependency`: No workspace crate may
  declare a mandatory (`optional = false`) dependency on `tessera-cast`.
  Enforced mechanically by `cargo xtask check-boundaries`.
- `[INV-ARCH-191] No Dead Cast Surfaces`: When Miracast is not compiled in (or
  no cast service, virtual display, or cast stream is active), the Control
  Center omits the Cast tile and default Settings builds omit the Cast module.

## Rejected Alternatives & Negative Knowledge

### Option 2: Delete `tessera-cast` and `tessera-cast-capture` immediately
- **Why considered**: Simplest possible tree if Miracast is never needed again.
- **Why rejected**: `tessera-cast-capture` (PipeWire DMA-BUF/SHM to VA-API
  H.264) and the validated WFD fixtures still have reference and reuse value.
  Isolating them behind opt-in compilation achieves zero default cost without
  discarding working code prematurely.

### Option 3: Keep `tessera-cast` unconditionally compiled and only hide UI
- **Why considered**: Fewer Cargo feature gates.
- **Why rejected**: Continues to couple every compositor build and package to
  Miracast crates and VA-API/FFmpeg native libraries, failing the goal of
  modular compile-time decoupling.

## Consequences

### Positive
- Default builds (`cargo build`), default tests (`cargo nextest run`), dev
  session launchers, and default installs (`make install`) no longer compile or
  stage Miracast binaries or require VA-API/FFmpeg headers.
- Default `tessera` spawns no cast supervisor thread and publishes no dead Cast
  UI surfaces.
- Core virtual-output, capture-backpressure, demand-pacing, and neutral cast
  protocol contracts remain intact.

### Negative / Trade-offs
- Maintaining a `miracast` feature introduces a second compilation profile for
  `tessera`, `tessera-settings`, and `tessera-tests`; CI keeps a targeted build
  check on the optional profile so it does not silently rot while frozen.
