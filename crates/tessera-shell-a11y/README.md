# tessera-shell-a11y

Native-free AT-SPI2 accessibility tree, Unix peer-credential authorization, and
D-Bus wire adapter for Tessera chrome
([ADR-0166](../../docs/adr/0166-decoupled-native-accessibility-architecture-across-compositor-and-optics.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- Maintain the minimal AT-SPI2 accessible node tree (`tree`).
- Enforce Unix socket peer authentication (`auth`).
- Serve AT-SPI2 D-Bus interfaces over `tessera-dbus` (`dbus`).

## Boundaries

- Must remain completely native-free (zero `optics-ui` or `optics-gfx`
  dependencies), mechanically enforced by `cargo run -p xtask -- check-boundaries`.
