# tessera-shell-catalog

Shared XDG application scanner, icon decoder, GPU `IconCache`, and bundled
built-in SVG icons (`assets/icons/`) used by both the `tessera` compositor and
the supervised `tessera-shell-client` process
([ADR-0297](../../docs/adr/0297-shell-client-panel-role-and-supervision.md),
[ADR-0311](../../docs/adr/0311-functional-data-tree-crate-owned-assets-and-declarative-destdir-install.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- Background XDG `.desktop` discovery and SVG/raster icon decoding (`Scanner`,
  `ScanRequest`, `ScanResult`).
- GPU texture upload (`build_icon_cache`, `build_builtin_icon_cache`,
  `IconCache`) producing `tessera_shell::IconSet` snapshots.
- Dock pin resolution and mutation helpers (`resolve_pinned`,
  `apply_pin_actions`, `materialize_pins_for_manual_edit`).
- Own the embedded canonical shell icons under `assets/icons/`.
