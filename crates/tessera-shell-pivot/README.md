# tessera-shell-pivot

`Super+Space` opens the unified zero-line row list and search field
([ADR-0151](../../docs/adr/0151-pivot-unified-intent-and-action-surface.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).
The `chrome-pivot` feature in `tessera-shell-client` selects this crate in the
supervised desktop shell. The Dock and Pivot share a panel, application
catalog (`tessera-shell-catalog`), and GPU icon cache.

## Preview

```bash
cargo run --locked -p tessera-shell-pivot --example pivot-preview
cargo run --locked -p tessera-shell-pivot --example pivot-preview -- --png /tmp/pivot.png
```

## Ownership

- `tessera-launch-services::IntentEngine` matches a committed query against
  application and window snapshots. It returns data and typed actions.
  Explicit prefixes and unified queries share the same matching rules.
- `PivotState` owns unified list selection, viewport scrolling and a result
  snapshot across both zero-query browsing (live windows then applications)
  and active search. Query changes reset selection. Catalog, window and locale
  updates invalidate the snapshot. Result navigation, layout, paint and Enter
  use that snapshot. Desktop IDs and window IDs survive list reordering.
- `rendering` resolves icons for visible rows in a zero-line Gestalt layout.
  GPU handles never enter search results. `motion` drives critically-damped
  reveal, height morphing, and selection glide springs.
- `widgets::text_field` owns committed UTF-8, selection and transient preedit.
  It uses Optics application-owned editing geometry so synchronous Shell
  key handling and Wayland edits share a cursor and selection anchor.
- `tessera-shell-client` publishes the focused field's logical caret rectangle
  and surrounding text. It applies edits on `done`, clears composition on
  focus loss, owns clipboard selections and forwards authorized actions.
  The compositor retains final launch, focus and session authority.

## Design decisions

The headless query engine (`tessera-launch-services::IntentEngine`) stays in
its own native-free crate so CLI and automation tools share it without linking
Optics. The Pivot UI component lives in `tessera-shell-pivot` on top of the
component-agnostic `tessera-shell` host so it builds, tests, and previews
independently while `tessera-shell-client`'s `chrome-pivot` feature keeps it
optional in minimal product builds.

A dedicated process would require separate input coordination, a new panel
role or a buffer handoff, and a strategy for sharing catalog and graphics
resources. The current queries only read in-memory snapshots. Application
discovery already runs off the UI thread. Revisit process isolation for a
provider that needs independent restart or different privileges. Keep file
indexing, network access and third-party code off the synchronous query path.

The shell has no agent submission endpoint. It suppresses those actions.
Headless consumers can inspect an agent intent without submitting a prompt.

## Verification

The shell unit tests exercise editing, pointer placement, selection and
catalog replacement. The `shell_client` end-to-end tests run the actual
panel on a private Wayland socket with Mesa software Vulkan. They check
the caret, composition, surrounding-text edits and clipboard transfer.
