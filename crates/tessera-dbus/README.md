# tessera-dbus

Minimal native D-Bus wire client and server runtime for Tessera.

## Responsibilities

- Pure Rust D-Bus binary wire framing, Unix credential authentication, and typed message marshaling.
- Shared by first-party system services (`tessera-network-system`, `tessera-cast`, and optional `dbus-system` / `chrome-accessibility` adapters) without pulling in heavyweight async D-Bus frameworks.
