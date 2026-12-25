# tessera-dbus

Minimal native D-Bus wire client and server runtime for Tessera.

## Responsibilities

- Pure Rust D-Bus binary wire framing, Unix credential authentication, and typed message marshaling.
- Shared by first-party system services (`tessera-network-system`, `tessera-bluetooth-system`, `tessera-idle`, `tessera-cast`, `tessera-shell-a11y`, and `tessera-shell-dial`'s SNI tray adapter) without pulling in heavyweight async D-Bus frameworks.
