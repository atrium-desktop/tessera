# tessera-wl-client

Shared Wayland client event-loop and XKB keyboard helpers for Tessera's standalone Wayland clients.

## Responsibilities

- Common `wayland-client` queue dispatch, seat/keyboard XKB keymap handling, and surface utility glue shared by `tessera-shell-client`, `tessera-lock`, `tessera-settings`, and `tessera-idle`.
- Keeps Wayland client plumbing out of `tessera-primitives` and prevents duplicated boilerplate across first-party applications.
