# Architecture

Tessera is a Linux Wayland compositor with a compositor-owned desktop shell.
gfx provides GPU rendering and optics-ui provides immediate-mode UI primitives;
Tessera owns protocol, policy, lifecycle, and platform integration.

Tessera separates ordinary desktop UI into one supervised, restartable Wayland
shell client (`tessera-shell`, built from `tessera-shell-client`,
[ADR-0297](../adr/0297-shell-client-panel-role-and-supervision.md)). The
compositor retains authority and scene-coupled chrome, and background workers
prepare data and perform service I/O. The ownership table and cutover rules are
recorded in
[ADR-0294](../adr/0294-compositor-authority-and-restartable-desktop-shell.md).

The current architecture is recorded by [ADR-0158](../adr/0158-clean-break-workspace-boundaries.md), [ADR-0159](../adr/0159-package-boundaries-follow-capabilities.md), [ADR-0160](../adr/0160-consolidate-application-subsystem.md), [ADR-0161](../adr/0161-rename-backend-to-platform.md), [ADR-0163](../adr/0163-decoupled-backdrop-blur-cache-and-continuous-fade.md), [ADR-0164](../adr/0164-universal-domain-pruning-and-primitives-canonization.md), [ADR-0348](../adr/0348-image-and-video-only-wallpaper.md), and [ADR-0349](../adr/0349-modular-shell-chrome-crates-and-component-previews.md).

## Domain Topology & Dependency Flow

The compositor and supervised shell client are separate binaries. Both host
chrome on the pure, component-agnostic `tessera-shell` contract while linking
only the chrome component crates they own ([ADR-0349](../adr/0349-modular-shell-chrome-crates-and-component-previews.md)).
The table shows selected direct Cargo dependencies.
The hard architectural dependency invariants are checked by
`cargo run -p xtask -- check-boundaries`.

| Consumer | Direct dependencies | Responsibility |
|---|---|---|
| `tessera` | `tessera-wayland`, `tessera-platform`, `tessera-composite`, `tessera-shell`, `tessera-shell-compositor`, `tessera-shell-catalog` | Own the display, input, scene, and compositor-owned trusted/scene-coupled chrome |
| `tessera-shell-client` | `tessera-wl-client`, `tessera-ipc`, `tessera-shell`, `tessera-shell-catalog`, `tessera-shell-{echo,skylight,dock,pivot,dial}` | Present ordinary desktop chrome and receive session state |
| `tessera-shell` | `tessera-design`, `tessera-desktop`, `tessera-i18n`, `tessera-primitives`, `tessera-authority` | Provide the pure, zero-feature chrome host, `Chrome` trait, shared widgets, and layout primitives |
| `tessera-config` | `tessera-desktop`, `tessera-theme` | Load preferences and resolve named palettes |
| `tessera-desktop` | `tessera-primitives`, `tessera-theme` | Define desktop state, policy and preference snapshots |

## Resource ownership

`tessera` (`crates/tessera`) is the composition root and main compositor binary.
It owns the display engine lifecycle (host, device, presentation surface,
canvas, renderer, and Wayland server) with strict teardown ordering, session
orchestration, configuration application, shell registration, IPC handler
implementation, security decisions, and process supervision.

`tessera-shell` provides the pure, component-agnostic optics-ui host (`Shell`),
the `Chrome: Any` trait, and shared `widgets`/`sheet`/`callout` primitives
([ADR-0021](../adr/0021-chrome-component-trait.md),
[ADR-0349](../adr/0349-modular-shell-chrome-crates-and-component-previews.md)).
Concrete chrome surfaces live in isolated crates that reflect the process
boundary in the Cargo graph: ordinary surfaces (`tessera-shell-dock`,
`tessera-shell-skylight`, `tessera-shell-pivot`, `tessera-shell-dial`,
`tessera-shell-echo`) run in the supervised `tessera-shell-client` process,
compositor-owned overlays (`Vista`, `Reel`, `Aperture`, `Ink`,
`PrivacyIndicator`, `HotZones`, `AgentFeedback`, `ControlledWindowGuard`, and
trusted modal prompts) live in `tessera-shell-compositor`, shared application
discovery and the GPU icon cache live in `tessera-shell-catalog`, and Settings
ships as the standalone `tessera-settings` Wayland application
([ADR-0238](../adr/0238-settings-is-a-standalone-application-behind-its-own-scope.md)).
Each component owns its placement-aware open, morph, and close motion by reading
`HotZonePolicy` ([ADR-0327](../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md));
`PrivacyIndicator` remains compositor-owned in `ChromeLayer::Privacy`
([ADR-0313](../adr/0313-privacy-indicator-outranks-every-presentation.md)) and acts as
Skylight's centered resting capsule while screen capture, casting, microphone
capture, or desktop control is live. Components declare an explicit [`ChromeLayer`]
stacking band (`WindowGuard < AmbientFeedback < Decoration < Ink < Modal <
Exclusive < Privacy`, [ADR-0314](../adr/0314-aux-plane-roles-and-explicit-chrome-layering.md))
and emit typed events. The compositor decides whether an event is authorized and
applies the corresponding desktop mutation. Persisted ScreenCast `restore_token`
grants are owned by `xdg-desktop-portal-atrium` after explicit `PickConfirm` opt-in
and audited or revoked from `tessera-settings`'s `Privacy` module over
`org.atrium.Portal.ScreenCastPermissions`
([ADR-0328](../adr/0328-tiered-screencast-persistence-and-revocation.md)).

Each host owns its application scanner. Dropping the scanner closes its
request channel, cancels the remaining icon batch and joins the worker.
This keeps SVG rasterization within the lifetime of the native libraries.

## Domain boundaries

Foundational geometry, physical colors, buffer descriptors, identities, and input primitives live in `tessera-primitives` (ADR-0164).
Window, workspace, layout, and desktop-preference rules live in `tessera-desktop`.
Application discovery, scale-aware icon-theme lookup, detached process execution,
and headless intent search live in `tessera-launch-services` (ADR-0164).
Actor authority, credentials, grants, observation leases, and interaction-domain policy live in `tessera-authority`.

The external compatibility boundary is `tessera-protocol`. It contains
versioned wire DTOs and audit vocabulary, and does not contain sockets,
threads, filesystem persistence, or GPU types. Unix framing, socket paths,
client connectivity, and the server dispatch loop live in `tessera-ipc`.
Bounded in-memory event ring storage lives in `tessera-audit` ([ADR-0260](../adr/0260-unified-in-memory-observability-event-bus.md)), and the zero-overhead-when-off native Flight Recorder and diagnostic analyzers live in `tessera-telemetry` ([ADR-0329](../adr/0329-native-flight-recorder-and-intent-first-diagnostics.md)).

## Platform and presentation

`tessera-wayland` owns Wayland object lifecycle, while
`tessera-wayland-protocols` contains generated protocol tables.
`tessera-platform` owns DRM/KMS (including position-neutral hardware auxiliary
planes `AuxPlaneInfo`, [ADR-0314](../adr/0314-aux-plane-roles-and-explicit-chrome-layering.md)),
nested display, seat, and input adapters.
`tessera-composite` owns buffer import, composition, damage, per-output plane
assignment (`DirectScanout` -> `AbovePrimary` (Overlay) -> `BelowPrimary`
(Underlay) -> `Composite`), stream production, and GPU readback capture encoding.
Active Workspace Agent sessions present a compositor-trusted minimalist
cool-white perimeter glow (`tessera-material::WorkspaceGlowFilter`,
[ADR-0315](../adr/0315-minimalist-cool-white-workspace-edge-glow.md)) over four
disjoint border strips on Primary, temporarily returning hardware plane bypasses
to Primary until the session completes. Ink, the interactive live screen
annotation glass (`tessera-shell-compositor::Ink`, `ChromeLayer::Ink`,
[ADR-0316](../adr/0316-live-screen-annotation-glass.md)), follows the same
Primary-first contract with a three-state `Destroyed` / `Editing` / `Pinned`
(click-through) lifecycle.

Wallpaper startup, configuration reload, and portal requests share one
background loader for file access, image and video decoding, and decoder
retirement ([ADR-0348](../adr/0348-image-and-video-only-wallpaper.md)). The compositor activates prepared content on its device and
replaces the scene only after its initial resources are ready. See
[ADR-0293](../adr/0293-wallpaper-preparation-outside-the-frame-loop.md).

Presentation code receives delivery and security decisions through session
callbacks. It cannot open sockets, resolve credentials, or choose which
consumer is allowed to observe a frame.

## Dependency direction

The dependency graph moves from stable values and domain rules toward platform,
presentation, shell, and finally session/application composition. The protocol
does not depend on the compositor. Shell components do not depend on Wayland or
renderer internals. The session is the only place allowed to assemble all
subsystems.

`cargo run -p xtask -- check-boundaries` verifies these rules from Cargo
manifests. This makes the package name and manifest dependency graph the source
of truth rather than a second directory taxonomy.

## Actor boundary

Agent support is an authority projection over desktop capabilities. The broker
authenticates a principal, resolves its scope, validates observation leases,
and dispatches authorized actions through the same session use cases that serve
human input. Planning, model inference, and long-term agent memory remain
outside Tessera. The MCP adapter is an independent process.

## Adding a subsystem

Use a module when code has one owner and no independent dependency or process
boundary. Create a package when the code needs an independently evolving API,
an independent process or feature, distinct platform resources, or a compiler-
enforced dependency restriction. Keep the public surface narrow and make the
owning subsystem perform all effects.
