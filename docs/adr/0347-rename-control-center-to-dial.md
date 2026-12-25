---
id: ADR-0347
title: "Rename Control Center to Dial"
status: accepted
date: 2026-12-25
scope: [shell, shell-client, design, desktop, i18n, wayland, settings, config]
superseded_by: null
negative_knowledge: true
---

# 0347. Rename Control Center to Dial

- Status: Accepted
- Date: 2026-12-25
- Amends: [ADR-0239](0239-the-control-center-is-a-right-anchored-sheet.md) and [ADR-0326](0326-flexible-hot-zone-placement-and-overview-preview.md).

## Context and Problem Statement

Every other Tessera shell surface carries a concise, single-word architectural,
optical, or tactile-instrument noun: **Dock** (berth), **Skylight** (overhead
glance aperture), **Vista** (panoramic overview), **Pivot** (intent fulcrum),
**Echo** (notification resonance), **Reel** (window strip), **Aperture**
(screen capture), and **Ink** (screen annotation).

**Control Center** was the lone exception: a borrowed two-word corporate UI
phrase that broke the shell's naming coherence across code, design tokens,
Wayland protocol entries, settings, and documentation.

## Decision Drivers

- Unify the shell's product vocabulary with a single-word noun that expresses
  hands-on, immediate tuning over live machine state (audio, displays,
  wireless, power, session, and Echo) — pairing with **Skylight** as a clear
  read/adjust pair (*Skylight glances, Dial tunes*).
- Avoid ambiguity with existing engineering terms inside the workspace and
  Linux stack (such as MCP/D-Bus/iwd/BlueZ/MPRIS bridges or color palettes).
- Preserve full backwards compatibility for existing user configuration files
  (`config.toml` hot zones, keybindings, gestures) and Wayland wire opcodes.

## Decision Outcome

Rename **Control Center** to **Dial** (Chinese localization: **调盘**) across
the entire workspace:

- **Product & Localization**: `en-US` uses `Dial`; `zh-CN` uses `调盘`, pairing
  naturally with `程序坞` (Dock), `天窗` (Skylight), and `全景视图` (Vista).
- **Design & Shell Crates**:
  - `tessera-design`: `ControlCenterColors` → `DialColors`,
    `Design::control_center_colors` → `Design::dial_colors`,
    `themes::control_center_feedback` → `themes::dial_feedback`.
  - `tessera-shell`: feature `chrome-control-center` → `chrome-dial`, module
    `components::control_center` → `components::dial`, struct `ControlCenter`
    → `Dial`, and corresponding `ChromeCommand`, `ChromeEvents`, `Chrome`, and
    `Shell` methods.
- **Desktop Models & Config Compatibility**:
  - `HotZoneTarget::Dial` serializes as `"dial"` and accepts legacy serde
    aliases `"control-center"`, `"control_center"`, and `"ControlCenter"`.
  - `Action::ToggleDial` and `GestureAction::Dial` accept canonical `"dial"` /
    `"toggle_dial"` as well as legacy `"control_center"` / `"controlcenter"`.
  - `TESSERA_PREVIEW` accepts `"dial"` as well as legacy `"control-center"` and
    `"control_center"`.
- **Wayland Protocol**:
  - `tessera_shell_panel_v1::surface` entry value `0` is renamed from
    `control_center` to `dial` (`ShellSurface::Dial = 0`), preserving wire ABI
    compatibility without bumping the protocol version.

### Invariants & Behavioral Boundaries

- Existing user `config.toml` files referencing `control-center` or
  `control_center` continue to parse into `HotZoneTarget::Dial`,
  `Action::ToggleDial`, and `GestureAction::Dial` with zero errors.
- Historical ADRs (`ADR-0001` through `ADR-0346`) remain immutable historical
  records and keep their original filenames and titles.

## Consequences

### Positive

- Zero semantic collision across all 44 workspace crates and Linux subsystem
  terminology.
- The shell's primary surfaces share one tactile-instrument / optical-space
  register: **Dock**, **Skylight**, **Dial**, **Vista**, **Pivot**, **Echo**,
  **Reel**, **Aperture**, and **Ink**.

### Negative / Trade-offs

- External scripts referencing `--features chrome-control-center` must update to
  `--features chrome-dial`.

## Rejected Alternatives & Negative Knowledge

### Using Bridge instead of Dial (Rejected)

Although **Bridge** pairs well with **Dock** and **Vista**, "bridge" already
carries heavy engineering meaning throughout the workspace (MCP bridge,
iwd/BlueZ/MPRIS/ScreenSaver bridges) and Linux networking, creating constant
lexical ambiguity.

### Using Palette instead of Dial (Rejected)

`palette` is already pervasive across `tessera-design`, `tessera-theme`, and
`tessera-avatar` for color palettes (~200 occurrences), causing severe naming
collision.

### Using Atrium instead of Dial (Rejected)

`Atrium` evokes a passive architectural hall rather than an active, hands-on
quick-tuning surface.

### Renaming Skylight to Louver (Rejected)

`Skylight` already communicates "top-mounted, light-admitting, read-only
glance" accurately; `Louver` implies adjustable shading slats and is less
immediately recognizable.

## Verification

- Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`.
- Run `cargo check -p tessera-shell-client --no-default-features --features chrome-dial`.
- Run `cargo run -p xtask -- i18n`, `check-adrs`, `check-docs`, and `check-boundaries`.
- Verify legacy config parsing tests in `tessera-desktop` and `tessera-config`.
