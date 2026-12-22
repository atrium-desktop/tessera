# System Architecture Governance

This document codifies the workspace topology, subsystem boundaries, and
non-negotiable architectural red-lines of Tessera.

The normative source of truth for any individual edge is
`xtask/dependency-policy.toml`, checked from Cargo metadata by
`cargo run -p xtask -- check-boundaries`. This document states the layering
intent that policy encodes.

---

## 1. Concentric Workspace Topology

Tessera organizes its Cargo workspace into concentric layers. Dependencies flow
strictly from outer layers inward; backward or circular dependencies across
layer boundaries are prohibited.

```text
┌─────────────────────────────────────────────────────────────────┐
│  Layer 5: Composition Root (`crates/tessera`)                   │
│  - Display engine ownership, session orchestration, teardown    │
├─────────────────────────────────────────────────────────────────┤
│  Layer 4: Presentation, Surfaces & First-Party Apps             │
│  - Chrome host: `tessera-shell`                                 │
│  - Shell process: `tessera-shell-client` (`tessera-shell`)      │
│  - Standalone apps & surfaces: `tessera-settings`,              │
│    `tessera-lock`, `tessera-wallpaper`, `tessera-avatar`        │
├─────────────────────────────────────────────────────────────────┤
│  Layer 3: Capabilities, Platform & Adapters                     │
│  - GPU & native graphics: `tessera-composite`,                  │
│    `tessera-material`, `tessera-scene`, `tessera-image`         │
│  - Hardware & Wayland: `tessera-platform`, `tessera-wayland`,   │
│    `tessera-wl-client`, `tessera-dbus`                          │
│  - Services & management: `tessera-launch-services`,            │
│    `tessera-assets`, `tessera-audio`, `tessera-control`,        │
│    `tessera-mcp`, `tessera-idle`, `tessera-network-system`,     │
│    `tessera-config`, `tessera-design`, `tessera-env`            │
│  - Optional Miracast (ADR-0338): `tessera-cast`,                │
│    `tessera-cast-capture`                                       │
├─────────────────────────────────────────────────────────────────┤
│  Layer 2: Domain Contracts & Wire                               │
│  - Desktop & network state: `tessera-desktop`,                  │
│    `tessera-network`                                            │
│  - Authority: `tessera-authority`                               │
│  - Wire protocol: `tessera-protocol`, `tessera-ipc`             │
│  - In-memory audit ring: `tessera-audit`                        │
├─────────────────────────────────────────────────────────────────┤
│  Layer 1: Axiomatic Primitives                                  │
│  - Physical values: `tessera-primitives`                        │
│  - Color definitions and resolution: `tessera-theme`             │
│  - Locale negotiation: `tessera-i18n`                           │
│  - Native telemetry: `tessera-telemetry`                        │
└─────────────────────────────────────────────────────────────────┘
```

The `tessera-wayland-protocols` package is a generated C ABI table owned by the
`tessera-wayland` boundary, not an independent layer. `tessera-i18n`'s message
tables are generated from its locale catalogs by `xtask i18n` (ADR-0283), but it
remains an ordinary typed crate with no build script and no dependencies.
`tessera-test-support` is test-only shared infrastructure and is never linked by
production binaries.

`tessera-theme` validates bundled and external palettes with one schema.
`tessera-config` resolves file references and samples each file before
reading it. The compositor hands the startup baseline to the configuration
worker so edits during backend initialization remain visible. On reload,
a broken theme keeps the previous palette while valid preference changes
still apply. The [Settings snapshot](../reference/ipc.md) carries both
variants to clients. Only the identifier is editable. `tessera-design`
maps the [semantic colors](design/foundations/color.md) to Optics surfaces.

---

## 2. Architectural Red-Lines

### 2.1 Composition-Root Resource Ownership
- **Red-Line**: The `tessera` binary owns the display engine lifecycle (host,
  GPU device, presentation surface, canvas, renderer, and Wayland server) with
  strict drop order ([ADR-0158](../adr/0158-clean-break-workspace-boundaries.md)).
- **Enforcement**: No production library depends on the `tessera` package
  ([ADR-0159](../adr/0159-package-boundaries-follow-capabilities.md)).

### 2.2 Protocol Purity
- **Red-Line**: `tessera-protocol` contains versioned wire DTOs and audit
  vocabulary only. It has no socket, filesystem persistence, or GPU
  dependency ([ADR-0158](../adr/0158-clean-break-workspace-boundaries.md)).
- **Enforcement**: Unix framing, socket paths, and client/server connection
  handling live in `tessera-ipc`; the composition root supplies application
  policy at the boundary.

### 2.3 Domain Isolation
- **Red-Line**: Domain packages (`tessera-desktop`, `tessera-authority`) cannot
  depend on platform, storage, transport, or graphics implementations.
  `tessera-primitives` holds foundational values only and cannot become a
  miscellaneous helper crate ([ADR-0159](../adr/0159-package-boundaries-follow-capabilities.md)).
- **Enforcement**: `check-boundaries` rejects any normal dependency outside the
  package's declared capability edge set.

### 2.4 Shell/Platform Firewall
- **Red-Line**: Chrome components in `tessera-shell` communicate through the
  component contract and cannot depend on Wayland or renderer internals. Shell
  components emit typed events; they do not mutate the server or write
  configuration directly ([ADR-0158](../adr/0158-clean-break-workspace-boundaries.md)).
- **Enforcement**: `tessera-shell` declares no `tessera-wayland`, `tessera-platform`,
  or `tessera-composite` normal edge.

### 2.5 Native-Library Build Ownership
- **Red-Line**: Native-library generation has exactly one build owner shared by
  its consumers. Subsystems must not use intermediate crates as passthrough
  re-export conduits ([ADR-0159](../adr/0159-package-boundaries-follow-capabilities.md)).
- **Enforcement**: `tessera-wayland-protocols` is built once for all consumers.

### 2.6 Test and Workspace Environment Isolation
- **Red-Line**: Automated tests, previews, and ephemeral tool runs must NEVER
  mutate, read, or depend on the host user's home directory (`$HOME`, `~/.config`,
  `~/.local`) or global host state. All stateful filesystem operations must isolate
  inside `tempfile::tempdir()` or local test scratch roots. Network listeners must
  bind ephemeral ports (`:0`) ([ADR-0201](../adr/0201-decouple-documentation-governance-from-agent-configuration-and-canonize-sandbox-isolation.md)).
- **Enforcement**: Dedicated test assertions enforce `tempdir` lifecycle and
  sandbox isolation (`[INV-ARCH-87]`).

### 2.7 Subsystem Modules Inside the Composition Root
- **Red-Line**: A host-service bridge that (a) links no client library, (b) ships
  no binary, and (c) reaches its service only through short-lived CLI probes is a
  **module** of the composition root, not a package — `bluetooth` (ADR-0175) and
  host `audio` control (ADR-0216). Each owns a backend trait, one live adapter,
  one parse seam testable against captured documents, and one contract-faithful
  mock. Grouping them into a shared "peripheral" package would bundle a
  frame-path input library, a D-Bus session, and a daemon-owned audio graph
  behind one manifest. By contrast, native short-form feedback playback links
  `libpipewire` and therefore lives in its own capability package,
  `tessera-audio` ([ADR-0318](../adr/0318-semantic-session-feedback-and-native-playback.md)).
- **The network service is the counterexample**: it owns a system D-Bus
  connection and ships the `tessera-networkd` process, so it is a package pair —
  `tessera-network` (pure contract and protocol) and
  `tessera-network-system` (backends and service). The compositor links only the
  former. See [ADR-0242](../adr/0242-networkmanager-owns-station-networking-behind-a-neutral-service.md).
- **Enforcement**: `check-boundaries` finds no package for the module
  subsystems, keeps the compositor's dependency set unchanged by them, and
  refuses a `tessera -> tessera-network-system` edge
  ([ADR-0159](../adr/0159-package-boundaries-follow-capabilities.md),
  [ADR-0216](../adr/0216-audio-subsystem-owns-both-directions-and-capture-is-a-privacy-reading.md)).

---

### 2.8 Runtime Ownership and Fault Isolation

[ADR-0294](../adr/0294-compositor-authority-and-restartable-desktop-shell.md)
defines the runtime boundary independently of crate boundaries. A shell
client receives only compositor-projected state, submits its own surfaces,
and uses scoped asynchronous actions. Compositor state, input and frame
scheduling remain authoritative when the shell stalls or disconnects.
Cross-process ingress uses bounded admission and per-iteration work limits.
The [verification contract](verification/runtime-architecture.md) defines
the checks required for a component cutover.

[ADR-0297](../adr/0297-shell-client-panel-role-and-supervision.md) makes that
boundary concrete. The compositor supervises one `tessera-shell` process per
session and hands it an anonymous Wayland endpoint, the only credential for
the private `tessera_shell_v1` panel role. The panel is one output-sized
surface above client windows and below compositor chrome. It hosts the Dock,
Pivot, the Control Center and the transient readings; the compositor keeps
trusted and scene-dependent chrome. The shell reads state and acts through
the IPC socket under the `tessera-shell` scope, and reports the facts the
compositor's input policy follows (input region, keyboard mode, reservation,
dock edge) as double-buffered role state. `tessera-shell-client` may not depend
on the server, platform, compositing engine or composition root
(`[INV-ARCH-178]`, `check-boundaries`).

## 3. Crate Addition and Workspace Integrity

1. **Flat Directory Layout**: Package directories are one level below `crates/`
   and match package names. Directory nesting grants no dependency rights.
2. **Modules by Default**: Retain a package only for a real API, process,
   platform boundary, feature boundary, or resource-ownership boundary. A large
   module with one owner remains a module.
3. **Explicit Dependency Policy**: Every production package has an explicit
   entry in `xtask/dependency-policy.toml`. Unknown packages fail
   validation — there is no default unrestricted role.
4. **Moving Code Preserves Behavior**: Refactors must preserve tests and
   behavior, and must not leave compatibility facade packages for removed names.

See [Project Layout](project-layout.md) for the source tree map and
per-package ownership notes.
