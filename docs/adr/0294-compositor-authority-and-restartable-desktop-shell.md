---
id: ADR-0294
title: "Compositor Authority and a Restartable Desktop Shell"
status: accepted
date: 2026-12-07
scope: runtime/session, shell, wayland, presentation
superseded_by: null
negative_knowledge: true
---

# 0294. Compositor Authority and a Restartable Desktop Shell

- Status: Accepted
- Date: 2026-12-07
- Amended by: [ADR-0296](0296-config-commits-and-stream-control-off-the-frame-path.md)
- Extended by: [ADR-0297](0297-shell-client-panel-role-and-supervision.md) — the shell protocol, supervisor, component inventory and cutover order
- Amends: [ADR-0021](0021-chrome-component-trait.md), [ADR-0158](0158-clean-break-workspace-boundaries.md)

## Context

Tessera's typed chrome contract separates component code from platform
implementation. The default shell still shares the compositor process, device,
frame loop, and failure domain. ADR-0293 established one working boundary for
wallpaper preparation. The desktop needs the same ownership discipline for
optional UI, service I/O, and authority-bearing scene effects.

## Ownership

| Owner | State and work |
| --- | --- |
| Compositor | Wayland clients and surface roles, input routing and grabs, focus, windows, workspaces, output geometry and reservations, interaction domains, security and session lock, scene, damage, buffer lifetime, presentation scheduling and KMS. |
| Compositor-owned scene interactions | Overview, window switcher, move/resize, workspace gestures and transitions, live window previews, display-confirmation safety state, trusted prompts and Agent feedback. Their input and rendering use the same authoritative scene. |
| One ordinary desktop shell per session | Dock UI, launcher, Control Center, tray presentation and notification presentation. It owns UI layout, interaction and motion for its own surfaces, using projected compositor state. The compositor owns notification routing, identifiers and policy. |
| Background work | Application and asset discovery, media parsing and decode, capture encoding and writing, configuration persistence, host-service calls, process launch and reaping. Workers are the default for trusted in-process work. A separate process earns its boundary through independent restart, distinct privilege, or an existing service contract. |
| Existing independent clients and services | Settings, locker, idle coordinator, network service and MCP adapter keep their existing authority boundaries. The locker owns authentication and its surfaces. The compositor owns input confinement, secure presentation and fail-closed lock state. |

## Shell protocol and lifecycle

The composition root supervises one shell instance. Each instance receives one
anonymous connected Wayland endpoint. Role admission belongs to that
compositor-created connection and its generation. A public-socket client,
an app ID, a PID, and a peer UID alone confer ordinary client authority.
A disconnected generation immediately loses its roles, pending intents,
reservations and grabs. Spawning, readiness monitoring, stopping and reaping
run independently of the frame loop, with bounded retry after failure.

Wayland commits carry shell pixels, input regions and surface lifetime. A
small, private versioned interface may add only the role, positioning,
reservation, and typed state/action messages that a migrated component needs.
The initial snapshot and subsequent revisions are compositor-owned projections.
Updates can coalesce by snapshot revision. Applicable requests enter the same
domain operations as local input, are checked against the current shell
generation, session state, and target, and complete asynchronously. Shell
actions have a dedicated allowlist. The shell obtains no generic administration,
input injection, capture or security override authority.

The compositor can continue handling input and producing frames while the shell
is stopped. It can reuse the last eligible committed surface buffer until a
new one is usable. Input and work-area policy never depend on a round trip to
the shell. A disconnect removes shell surfaces and makes their areas usable
again. Reconnection publishes current state. Transient requests, input and
grabs from the previous generation expire with that connection.

Compositor-owned effects sample the scene locally. A migrated surface can
request a bounded, validated scene effect where the feature needs one. Live
previews keep their pixels in the compositor. The shell owns its own rendering
resources and transfers surface buffers through Wayland.

## Scheduling contract

The frame loop applies ready domain mutations and records or submits ready
render work. External producers use bounded admission, event-driven wakeups,
and bounded work per iteration. Replaceable snapshots retain the latest value.
Receipt-bearing requests fail explicitly at capacity or when they expire before
admission to the mutation. Once a durable or platform operation starts, its
result carries the authoritative outcome. Backlogs and blocked peers cannot
force the loop to wait. GPU buffer readiness is per surface or output, with
explicit lifetime and fallback to an eligible earlier buffer.

The compositor traces preparation, input, rendering, submission and actual
presentation by output. Shell generations and request kinds identify client
latency. Deadlines and wakeups identify queue delay. Wall time for a worker is
measured separately from CPU work and presentation delay on the compositor.

## Implementation and cutover

The shared frame mailbox provides bounded admission for desktop commands,
transactions, Settings, system control, Interaction Domain management and wallpaper. Desktop commands
acknowledge queue admission. Receipt-bearing mutations use one atomic
admission decision so an expired request cannot later execute. A timeout after
admission explicitly reports an unknown outcome if the final receipt cannot
be delivered. The listener-free Wayland test
entry point uses real connected endpoints and the same client registration as
the production Wayland server. It establishes connectivity and teardown. A shell
role and its authority are added with the first migrated surface. The idle
coordinator uses the session child launcher, which resolves and starts the
executable on a worker and wakes the main loop with its result. An idle
coordinator that ignores replacement is terminated after a bounded grace
period.

The shell executable's client host links Wayland client and shared UI libraries.
Server protocol code, platform adapters, and compositor authority stay on the
server side of the crate dependency boundary. Shared UI may retain its typed
component API within either host.

Build and verify the first low-coupling notification surface before moving the
launcher and Control Center. Evaluate Dock as separate ordinary UI and live
scene interaction. Remove the old implementation of each migrated surface at
its cutover so the deployed session has one owner for its input, state and
pixels. The component API remains an in-process UI boundary wherever its
rendering is owned by that process.

The [runtime architecture verification contract](../dev/guides/verification/runtime-architecture.md)
defines the required gates for advancing each stage.
