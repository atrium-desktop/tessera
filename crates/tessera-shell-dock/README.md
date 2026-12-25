# tessera-shell-dock

Four-edge adaptive application Dock (`Dock`), hover window previews, and
application context menu (`AppMenu`) for the Tessera shell
([ADR-0298](../../docs/adr/0298-dock-shell-thread-unified-interactive-bounds-and-global-window-sync.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- Present pinned and running applications along `Bottom`, `Top`, `Left`, or
  `Right` edges with spring-driven reveal, drag reorder, edge relocation, and
  fullscreen/maximized auto-hide.
- Render application context menus (`AppMenu`) and emit typed intents
  (`take_pin_actions`, `take_reorder`, `take_position`, `take_toggle_pivot`,
  `take_toggle_vista`).
- Report minimize-target tile rects and work-area reservations through the
  `tessera_shell::Chrome` trait.

## Preview

```bash
cargo run --locked -p tessera-shell-dock --example dock-preview
cargo run --locked -p tessera-shell-dock --example dock-preview -- --edge left --png /tmp/dock.png
```
