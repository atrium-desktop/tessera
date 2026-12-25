# tessera-shell-preview

Development-only standalone Wayland preview harness, offline Dark+Light HiDPI
PNG exporter, realistic mock desktop host (`HostState`), and shared headless
chrome test utilities (`testing`)
([ADR-0278](../../docs/adr/0278-development-previews-are-cargo-examples.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- Provide a unified Vulkan GPU-accelerated Wayland preview window
  (`dev.tessera.<Name>Preview`) with fractional HiDPI (`wp_fractional_scale_v1`
  + `wp_viewport`), native cursor shapes (`wp_cursor_shape_manager_v1`),
  `tessera_wl_client::ScrollFrame` wheel/touchpad handling, vsync frame pacing,
  XKB keyboard/UTF-8 input, click/Space empty-stage reopen, and `--ready-fd`
  synchronization.
- Attach a collapsible, responsive Inspector drawer (`F12` / header `Hide`
  button, or `--inspector`/`--no-inspector`) — automatically docking at `320px`
  on the right or as a 2-column bottom tray on wide-short components and narrow
  tiles — built with native `optics-ui` widgets (`switch`, `segmented`,
  `slider_with`, `scroll_area`) styled through Tessera's `SettingsColors`
  (`controls.rs`), rendered on the same GPU canvas pass inside a hardware clip
  rect so the production stage stays 100% unobstructed and offline `--png` /
  `--ready-fd` captures remain pure stage-only.
- Standardize the ADR-0278 CLI (`--theme`, `--high-contrast`,
  `--reduced-motion`, `--size`, `--scale`, `--ready-fd`, `--png`,
  `--inspector`, `--no-inspector`, `-h`, `-V`).
- Supply realistic self-looping mock desktop state (`HostState`) so toggles,
  sliders, notifications, dock pins, and window lists respond without running
  the compositor or system daemons.
- Share headless unit-test helpers (`testing::{present, input_at,
  assert_input_region_covers_capture, assert_converges_to_idle}`) across chrome
  crates.

## Boundaries

- **Dev-only**: forbidden as a `normal` dependency in every workspace package,
  mechanically enforced by `cargo run -p xtask -- check-boundaries`.
- Depends only on `tessera-shell` core (never on concrete chrome crates).
