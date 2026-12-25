---
id: ADR-0349
title: "Modular shell chrome crates and standalone per-component previews"
status: accepted
date: 2026-12-25
scope: shell, architecture, dev/testing, dependencies
superseded_by: null
negative_knowledge: true
---

# 0349. Modular shell chrome crates and standalone per-component previews

- Status: Accepted
- Date: 2026-12-25
- Deciders: Tessera Maintainers
- Amends: [ADR-0021](0021-chrome-component-trait.md) (`Chrome: Any`, `ChromeExclusivity`, and component-agnostic `Shell` without built-in component modules or per-component commands/events), [ADR-0278](0278-development-previews-are-cargo-examples.md) (extends `<name>-preview` Cargo examples to every shell chrome crate via a dev-only `tessera-shell-preview` harness), [ADR-0297](0297-shell-client-panel-role-and-supervision.md) (splits ordinary shell chrome, compositor chrome, application catalog, and AT-SPI accessibility into dedicated workspace crates), [ADR-0311](0311-functional-data-tree-crate-owned-assets-and-declarative-destdir-install.md) (bundled shell icons live under `crates/tessera-shell-catalog/assets/icons/`)
- Related: [ADR-0263](0263-first-party-crates-carry-the-tessera-namespace-prefix.md) (package naming conformity), [ADR-0174](0174-universal-model-motion-view-chrome-architecture.md) (`INV-ARCH-49` motion lint), [ADR-0166](0166-decoupled-native-accessibility-architecture-across-compositor-and-optics.md) (AT-SPI bridge)

---

## Context and Problem Statement

`crates/tessera-shell` grew into a ~53k-LOC monolith bundling:

1. **The generic chrome host (`Shell`, `Chrome` trait, `widgets`, `sheet`, `callout`)**,
2. **All ordinary shell-client surfaces** (Dial + MPRIS + persona + SNI tray, Echo banners/history, four-edge Dock + AppMenu, Pivot launcher, Skylight HUD + calendar + BatteryAlert),
3. **All 12 compositor-owned trusted/scene-dependent surfaces** (Vista, Reel, Ink, Aperture, AgentFeedback, ControlledWindowGuard, HotZones, PrivacyIndicator, AppPicker, SecretPrompt, ConfirmPrompt, CapabilityPrompt),
4. **Shared infrastructure** (XDG app scanner + GPU `IconCache` + embedded SVG assets, and the Optics-free AT-SPI D-Bus tree).

This created four structural defects:

- **Feature-flag leakage and fake decoupling**: `tessera-shell` carried 7 Cargo features (`app-catalog`, `chrome-dock`, `chrome-pivot`, `chrome-dial`, `chrome-tray`, `chrome-accessibility`, `persona`), yet every feature toggled modules inside one compilation unit. Editing one line in Dial recompiled Dock, Pivot, Vista, Reel, and every compositor prompt.
- **God-object host contract**: `Chrome`, `ChromeCommand`, `ChromeUpdate`, and `ChromeEvents` leaked dozens of single-component methods, variants, and fields (`toggle_dial`, `start_reel`, `confirm_pick_answered`, `dock_pin_actions`, etc.), violating the original pure-host intent of [ADR-0021](0021-chrome-component-trait.md).
- **Inverted process boundaries**: The `tessera` compositor and `tessera-shell-client` both depended on the same monolithic library crate instead of expressing their [ADR-0297](0297-shell-client-panel-role-and-supervision.md) ownership boundary in the Cargo dependency graph.
- **Monolithic UI preview**: Iterating on a single chrome surface required either running a full nested compositor or maintaining an ad-hoc monolithic multi-component playground window inside `tessera-shell`, fighting against [ADR-0278](0278-development-previews-are-cargo-examples.md).

## Decision Drivers

- **Sub-second component iteration**: Editing one chrome component (e.g., `tessera-shell-dial` or `tessera-shell-dock`) must compile and test only that crate and its standalone `<name>-preview` example without touching unrelated surfaces.
- **Pure, zero-feature core contract**: `tessera-shell` must know nothing about concrete chrome components, have zero Cargo features, and drop all domain-specific dependencies (`tessera-dbus`, `tessera-launch-services`, `tessera-assets`, `tessera-avatar`, `zeroize`, `calendrical_calculations`, `base64`, `percent-encoding`).
- **Process boundary reflected in Cargo DAG**: `tessera` links only `tessera-shell-compositor` (+ `tessera-shell-catalog`); `tessera-shell-client` links only ordinary chrome crates (`tessera-shell-{echo,skylight,dock,pivot,dial}` + `tessera-shell-catalog`), with zero cross-contamination mechanically enforced by `xtask check-boundaries`.
- **Standalone, unobstructed previews per ADR-0278**: Each chrome crate owns its own `<name>-preview` Cargo example (`test = true`, `dev.tessera.<Name>Preview` `app_id`, `--size`, `--ready-fd`, `--theme`, `--png`) powered by a dev-only `tessera-shell-preview` harness.

## Decision Outcome

Decompose `tessera-shell` cleanly into **10 focused workspace crates** with strict acyclic boundaries:

| Crate | Role | Key dependencies |
| :--- | :--- | :--- |
| `tessera-shell` | Pure, **zero-feature** chrome host (`Shell`, `Chrome: Any`, `ChromeExclusivity`, `ChromeLayer`, `ChromeCommand`, `ChromeUpdate`, `ChromeEvents`, `widgets`, `sheet`, `callout`, `privacy_slot`, `scene`) | `optics-ui`, `optics-gfx`, `tessera-design`, `tessera-desktop`, `tessera-i18n`, `tessera-primitives`, `tessera-authority` |
| `tessera-shell-catalog` | Shared XDG app scanner, icon decoder, GPU `IconCache`, and `assets/icons/*.svg` | `tessera-shell`, `tessera-assets`, `tessera-launch-services`, `optics-gfx` |
| `tessera-shell-a11y` | Native-free (zero Optics) AT-SPI tree, peer auth, and D-Bus adapter ([ADR-0166](0166-decoupled-native-accessibility-architecture-across-compositor-and-optics.md)) | `tessera-dbus`, `tessera-primitives` |
| `tessera-shell-echo` | `Echo` notification history presenter + `EchoToast` banner stack + `echo-preview` | `tessera-shell` |
| `tessera-shell-dial` | `Dial` quick-settings sheet + MPRIS + persona + SNI `tray` + `dial-preview` | `tessera-shell`, `tessera-shell-echo`, `tessera-dbus`, `tessera-avatar` |
| `tessera-shell-dock` | Four-edge `Dock` + `AppMenu` + `dock-preview` | `tessera-shell` |
| `tessera-shell-pivot` | `Pivot` intent launcher/search + `pivot-preview` | `tessera-shell`, `tessera-launch-services` |
| `tessera-shell-skylight` | `Skylight` HUD + calendar clock + `BatteryAlert` + `skylight-preview` & `battery-alert-preview` | `tessera-shell`, `calendrical_calculations` |
| `tessera-shell-compositor` | All 12 compositor-owned trusted/scene-dependent surfaces + `prompts-preview`, `vista-preview`, `reel-preview`, `ink-preview`, `aperture-preview`, `overlays-preview` | `tessera-shell`, `tessera-assets`, `tessera-authority`, `zeroize` |
| `tessera-shell-preview` | **Dev-only** Vulkan GPU Wayland preview host with responsive attached `optics-ui` Inspector drawer, ADR-0278 CLI, `HostState`, headless `--png` exporter, and shared `testing` helpers | `tessera-shell`, `tessera-wl-client`, `wayland-client`, `ash`, `flate2` |

### Core Host Purification (`tessera-shell`)

1. **`Chrome: Any` typed host access**: `Shell` exposes `component<T>()`, `component_mut<T>()`, `with_component_mut<T, R>()`, and `with_component_events<T, R>()`. Single-component commands, state queries, and event drains live as inherent methods on each component type rather than on `Shell`, `ChromeCommand`, or `ChromeEvents`.
2. **Generalized presentation policy**: Single-component host queries are replaced by orthogonal `Chrome` predicates:
   - `exclusivity(&self) -> ChromeExclusivity` (`None < Modal < Exclusive < Superseding`)
   - `freeze_exclusive_active(&self) -> bool`
   - `immersive_active(&self) -> bool`
   - `suppresses_edge_hot_zones(&self) -> bool`
   - `suppresses_notification_banners(&self) -> bool`
   - `uses_app_catalog(&self) -> bool`
   - `invalidates_on_window_move(&self) -> bool`
3. **Minimal `ChromeCommand` and `ChromeEvents`**: `ChromeCommand` carries only broadcast lifecycle commands (`DismissModal`, `CloseImmersive`). `ChromeEvents` carries only cross-cutting intents shared across multiple surfaces (`scene_changed`, `immediate_rebuild`, `lock`, `clicked`, `window_actions`, `open_builtin`, `spawn`, `system_actions`, `settings_actions`, `dismissed_notifications`, `clipboard_copy`).
4. **Shared privacy geometry seam (`tessera_shell::privacy_slot`)**: `Skylight` (`tessera-shell-skylight`) and `PrivacyIndicator` (`tessera-shell-compositor`) share the edge-anchor and privacy-capsule geometry through `tessera_shell::privacy_slot` with zero cross-dependency between the two component crates.
5. **Host-side orchestration stays in hosts**:
   - `tessera-shell-client` owns ordinary-chrome mutual exclusion (Dial/Echo ↔ Pivot) and feature-gated optional chrome (`chrome-dock`, `chrome-pivot`, `chrome-dial`) via its internal `chrome` module.
   - `tessera` owns compositor-chrome orchestration via its internal `runtime::chrome::CompositorChrome` extension trait.

### Mechanical Architecture Enforcement

`cargo run -p xtask -- check-boundaries` enforces every invariant on every PR:

1. `tessera-shell` core must never depend on `tessera-dbus`, `tessera-launch-services`, `tessera-assets`, `tessera-avatar`, `zeroize`, `calendrical_calculations`, `base64`, `percent-encoding`, or any `tessera-shell-*` crate.
2. `tessera-shell-preview` is forbidden as a `normal` dependency in every workspace package (`[dev-dependencies]` only).
3. `tessera` must never carry normal dependencies on ordinary shell-client crates (`tessera-shell-{dial,dock,echo,pivot,skylight,a11y}`).
4. `tessera-shell-client` must never depend on `tessera-shell-compositor`.
5. Component sibling crates (`tessera-shell-{echo,dial,dock,pivot,skylight,compositor}`) are strictly isolated from each other, with the single explicit exception `tessera-shell-dial -> tessera-shell-echo` (shared Echo notification history rendering).
6. `tessera-shell-a11y` must never depend on `optics-ui` or `optics-gfx` (remains in the native-free CI job).
7. Every chrome component crate carries a `clippy.toml` enforcing `INV-ARCH-49` (disallowing raw `f32::exp`/`f64::exp` in favor of `tessera_shell::widgets::motion`).

## Consequences

### Positive

- Changing a single surface (e.g., Dial, Dock, Pivot, Skylight, Echo) recompiles and links only that crate (~0.6–1.4 s incremental) instead of the entire 53k-LOC shell stack.
- Every chrome surface has an isolated, unobstructed, ADR-0278-compliant `<name>-preview` example that supports both interactive Wayland windows and deterministic headless `--png` Dark+Light captures, with `test = true` enforced in CI.
- `tessera-shell-a11y` compiles and tests in the fast native-free CI job without Optics.
- No production binary can accidentally link preview or mock code.

### Negative / Trade-offs

- Adding a new chrome component crate requires adding its `Cargo.toml`, `build.rs` (Optics rpath relay), `clippy.toml` (`INV-ARCH-49`), `README.md`, and updating `xtask check-boundaries` if it introduces a new architectural boundary.
- Each chrome host (`tessera` and `tessera-shell-client`) explicitly wires the components it owns through typed `Shell::component*` calls instead of calling monolithic methods on `Shell`.
