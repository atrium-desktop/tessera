# tessera-dbus

Minimal native D-Bus wire client and server runtime for Tessera.

## Responsibilities

- Pure Rust D-Bus binary wire framing, Unix credential authentication, and typed message marshaling.
- Shared by first-party system services (`tessera-network-system`, `tessera-bluetooth-system`, `tessera-idle`, `tessera-cast`, and optional `chrome-accessibility` / `chrome-tray` adapters) without pulling in heavyweight async D-Bus frameworks.
