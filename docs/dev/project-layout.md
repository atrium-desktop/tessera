# Project Layout

Tessera uses a flat Cargo workspace. Every package is named `tessera` or
`tessera-<role>`, lives directly under `crates/`, and its directory name
matches its package name; the root `tests/` (`tessera-tests`) and `xtask/`
members are the only exceptions
([ADR-0263](../adr/0263-first-party-crates-carry-the-tessera-namespace-prefix.md),
enforced by `cargo run -p xtask -- package-conformity`). Package names carry
the architectural role; directory nesting does not grant dependency rights.

## Source tree

```text
crates/
  tessera                 composition root binary, display resource lifecycle, and session orchestration
  tessera-assets          theme asset decoding: vector sources and premultiplied-BGRA rasters (ADR-0233)
  tessera-audio           bounded short-form native PipeWire audio playback (ADR-0318)
  tessera-audit           bounded in-memory Actor audit event ring buffer (ADR-0260)
  tessera-authority       actor identity, credentials, grants, ceilings, capabilities, and observation leases
  tessera-avatar          profile contract, static portraits and live reload
  tessera-cast            optional out-of-process Miracast caster and cast capability probe (ADR-0192, ADR-0338)
  tessera-cast-capture    optional zero-copy PipeWire DMA-BUF to VA-API H.264 capture helper binary (ADR-0338)
  tessera-composite       GPU composition, damage tracking, scanout, streams, and capture encoding
  tessera-config          declarative configuration schema, loader, and live reload
  tessera-control         domain-oriented session control and command dispatch library for tessera
  tessera-dbus            minimal native D-Bus wire client and server runtime
  tessera-design          product surface tokens, sound cues, and material factories
  tessera-desktop         pure desktop state, windows, workspaces, layouts, and deterministic rules
  tessera-env             shared process environment, structured log seam, and runtime hygiene
  tessera-i18n            locale negotiation and generated translated message tables (ADR-0283)
  tessera-idle            out-of-process idle detection and inhibition sidecar
  tessera-image           image decoding/encoding kernels (PNG/JPEG/WebP)
  tessera-ipc             Unix socket transport, framing, client, and server connection handling
  tessera-launch-services desktop application discovery, icon lookup, process launching, and intent search (ADR-0164)
  tessera-lock            standalone session lock client
  tessera-material        frosted and liquid-glass backdrop shaders on Optics gfx (ADR-0262)
  tessera-mcp             Model Context Protocol adapter daemon
  tessera-nora            first-party out-of-process AI desktop steward over Unified Entry (ADR-0341)
  tessera-network         pure network snapshots, backend contract, and service protocol (ADR-0242)
  tessera-network-system  Kestrel/NetworkManager backends and the tessera-networkd service (ADR-0242)
  tessera-bluetooth       pure Bluetooth snapshots, backend contract, and service protocol (ADR-0339)
  tessera-bluetooth-system BlueZ backend and the tessera-bluetoothd service (ADR-0339)
  tessera-platform        DRM/KMS, nested, and headless display, seat, and input adapters
  tessera-primitives      foundational physical geometry, color, buffer descriptor, identity, and input primitives (ADR-0164)
  tessera-protocol        versioned wire DTOs and audit vocabulary (zero socket/GPU dependencies)
  tessera-settings        standalone desktop settings application
  tessera-shell           pure zero-feature Optics UI chrome host (`Shell`, `Chrome: Any`, shared widgets/sheets) (ADR-0021, ADR-0349)
  tessera-shell-a11y      native-free AT-SPI accessibility tree, peer auth, and D-Bus bridge (ADR-0166, ADR-0349)
  tessera-shell-catalog   shared XDG application scanner, icon decoder, GPU `IconCache`, and built-in SVG icons (ADR-0349)
  tessera-shell-client    the supervised shell process (`tessera-shell`) hosting ordinary chrome (ADR-0297, ADR-0349)
  tessera-shell-compositor compositor-owned trusted and scene-dependent chrome surfaces (Vista, Reel, Ink, Aperture, prompts) (ADR-0349)
  tessera-shell-dial      Dial quick-settings sheet, MPRIS media deck, persona header, and SNI tray host (ADR-0347, ADR-0349)
  tessera-shell-dock      four-edge adaptive application Dock, hover previews, and application context menu (ADR-0349)
  tessera-shell-echo      Echo notification history view and transient toast banner stack (ADR-0349)
  tessera-shell-pivot     Pivot unified system intent, application search, and action launcher (ADR-0151, ADR-0349)
  tessera-shell-preview   dev-only standalone Wayland preview harness, PNG exporter, and headless test helpers (ADR-0278, ADR-0349)
  tessera-shell-skylight  Skylight floating status HUD, wall-clock calendar formatter, and low-battery barrier (ADR-0349)
  tessera-telemetry       zero-overhead-when-off native Flight Recorder and diagnostic analyzers (ADR-0329)
  tessera-theme           theme schema, built-in catalog, and semantic color resolution
  tessera-wallpaper       desktop image and video wallpaper runtime
  tessera-wayland         Wayland protocol handlers and client state machines
  tessera-wayland-protocols generated Wayland C ABI interface tables
  tessera-wl-client       shared Wayland client event-loop and XKB keyboard helpers
  tessera-test-support    shared test-only infrastructure (dev-dependency only)
tests/                    root external suites: common/, integration/, e2e/, fixtures/
data/                     installable system integration files (ADR-0311)
xtask/                    repository architecture gates and i18n codegen (`cargo run -p xtask --`)
Makefile                  standard GNU/DESTDIR packaging installer (ADR-0311)
```

Embedded binary assets live inside the crate that owns them
(`crates/tessera-assets/assets/cursors/`, `crates/tessera-cast/assets/pattern_720p.h264`,
`crates/tessera-shell-catalog/assets/icons/`, `crates/tessera-wallpaper/assets/`);
test media lives under `tests/fixtures/` (ADR-0311).

Repository-level tool configuration sits at the root:

| File | Owns |
|------|------|
| `rust-toolchain.toml` | The pinned compiler and the `rustfmt`/`clippy` components CI uses |
| `clippy.toml` | Workspace lints shared by every crate |
| `typos.toml` | Spell-check allowances for protocol identifiers and project vocabulary |
| `deny.toml` | Supply-chain policy: advisories, license allowlist, wildcard requirements, dependency sources |
| `.config/nextest.toml` | Test profile, exclusive-resource groups, and the setup script that builds the sibling binaries |
| `.cargo/optics-local.toml` | The opt-in sibling-Optics `[patch]` and `OPTICS_DYNAMIC=1` template (never the committed configuration) |

`tessera-test-support` is not a production package. It owns environment guards, scratch
directories, socket names, polling, and workspace/binary lookup shared by
in-crate tests and the root external suites.

## Ownership rules

`tessera-primitives` contains foundational stable physical and geometric values only. Desktop policy
belongs to `tessera-desktop`; authority and identity policy belongs to
`tessera-authority`; external compatibility belongs to `tessera-protocol`.
None of those packages may depend on sockets, Wayland, GPU bindings, or UI.

The `tessera` binary is the composition root. It owns display engine resources
(host, device, presentation surface, canvas, renderer, and Wayland server) with
strict drop order, executes desktop use cases, applies configuration, and
supervises child adapters. Shell components in `tessera-shell` emit typed events;
they do not mutate the server or write configuration directly.

Wire protocol types live in `tessera-protocol` with zero socket, filesystem,
or GPU dependencies. Unix framing, socket paths, and client/server
abstractions live in `tessera-ipc`. Bounded in-memory event ring storage lives in
`tessera-audit` (ADR-0260).

Application discovery, icon lookup, process launching, and intent search live
in `tessera-launch-services` (ADR-0164). Theme asset bytes and pixels — SVG/SVGZ
sources via in-process `librsvg-2.0` + `cairo`, icon rasters, symbolic
recolouring — live in `tessera-assets` (ADR-0233, ADR-0261). GPU capture
encoding is integrated into `tessera-composite`.

Create a new package only for an independent public API, process, feature or
platform boundary, resource owner, or compile-time dependency restriction. A
large module with one owner remains a module.

## Dependency verification

The boundary check reads `cargo metadata` and validates every edge against explicit capabilities:

```bash
cargo run -p xtask -- check-boundaries
```

The check runs in CI. Full workspace validation uses `cargo nextest run`.
