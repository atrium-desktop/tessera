# tessera-shell

`tessera-shell` is the pure, zero-feature chrome host shared by both chrome
hosts in Tessera: the `tessera` compositor (via `tessera-shell-compositor`)
and the supervised `tessera-shell` process (`tessera-shell-client`, via the
ordinary chrome crates) ([ADR-0021](../../docs/adr/0021-chrome-component-trait.md),
[ADR-0297](../../docs/adr/0297-shell-client-panel-role-and-supervision.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- Own the `optics-ui` context bound to the hosting process's `optics-gfx` device
  and drive quiescent scene capture, damage assessment, and backdrop body
  collection.
- Define the component-agnostic [`Chrome`](src/component/mod.rs) trait (`Chrome: Any`),
  [`ChromeLayer`](src/component/mod.rs), [`ChromeExclusivity`](src/component/mod.rs),
  broadcast [`ChromeCommand`](src/component/mod.rs), [`ChromeUpdate`](src/component/mod.rs),
  and cross-cutting [`ChromeEvents`](src/component/mod.rs).
- Provide typed component access on `Shell` (`component<T>()`,
  `component_mut<T>()`, `with_component_mut`, `with_component_events`) so each
  component owns its own commands, queries, and event drains without leaking
  into the core host.
- Provide shared chrome UI primitives: `widgets` (including `widgets::motion`
  for `INV-ARCH-49`), `sheet`, `callout`, `privacy_slot`, and `scene`.

## Boundaries

- `tessera-shell` carries **zero Cargo features** and contains **zero concrete
  chrome components**.
- Forbidden dependencies (mechanically enforced by `cargo run -p xtask -- check-boundaries`):
  `tessera-dbus`, `tessera-launch-services`, `tessera-assets`, `tessera-avatar`,
  `zeroize`, `calendrical_calculations`, `base64`, `percent-encoding`, and any
  `tessera-shell-*` crate.
- Component implementations live in dedicated sibling crates:
  - Ordinary shell-client chrome: `tessera-shell-echo`, `tessera-shell-dial`,
    `tessera-shell-dock`, `tessera-shell-pivot`, `tessera-shell-skylight`
  - Compositor-owned chrome: `tessera-shell-compositor`
  - Shared application catalog & icons: `tessera-shell-catalog`
  - Native-free AT-SPI bridge: `tessera-shell-a11y`
  - Dev-only preview harness: `tessera-shell-preview`

## Related Documentation

- [ADR-0021: Chrome component trait](../../docs/adr/0021-chrome-component-trait.md)
- [ADR-0297: Shell client panel role and supervision](../../docs/adr/0297-shell-client-panel-role-and-supervision.md)
- [ADR-0349: Modular shell chrome crates and component previews](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)
- [Previews authoring & usage guide](../../docs/dev/guides/verification/previews.md)
