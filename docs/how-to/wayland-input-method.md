# How to Run a Wayland Input Method

tessera supports native Wayland input methods on the physical seat. Applications
publish editor state through `zwp_text_input_manager_v3`; a compositor-supervised
input-method daemon consumes that state through `zwp_input_method_manager_v2`
and uses `zwp_virtual_keyboard_manager_v1` for unhandled keys.

## Security Model

The public `WAYLAND_DISPLAY` socket is fail-closed for privileged Wayland
globals: `wayland-info` on `WAYLAND_DISPLAY` advertises
`zwp_text_input_manager_v3`, while intentionally hiding
`zwp_input_method_manager_v2` and `zwp_virtual_keyboard_manager_v1` from
ordinary and sandboxed clients.

Instead, tessera launches your configured input-method daemon over a private,
pre-authenticated `WAYLAND_SOCKET` (with `WAYLAND_DISPLAY` stripped) carrying
strictly `Action::InputInject`. Standard Wayland input methods (`typio`,
`fcitx5`, `ibus`, `squeekboard`) consume `WAYLAND_SOCKET` automatically through
`libwayland-client` with no daemon changes required.

## Configure the Input Method

Add an `[input_method]` section to `~/.config/tessera/config.toml`:

```toml
[input_method]
command = ["typio"]
```

You may pass arguments or an absolute path (for example
`command = ["/usr/bin/typio", "-v"]`), or temporarily disable launch without
removing `command` by setting `enabled = false`.

Changes to `[input_method]` hot-reload automatically: tessera cleanly stops the
previous daemon with `SIGTERM` (allowing engines such as Rime to flush user
dictionaries) before launching the replacement.

## Disable Standalone User Units

If you previously enabled a standalone `systemd --user` unit for your input
method, disable it so two daemon instances do not compete for the same runtime
socket or engine state:

```bash
systemctl --user disable --now typio.service
```

## Verify Operation

Check the compositor journal:

```bash
journalctl --user -u tessera.service -g 'input_method|typio' -n 50
```

You should see tessera attach an input-method generation and start `typio`, and
`typio` should bind `zwp_input_method_manager_v2` and
`zwp_virtual_keyboard_manager_v1` without reporting `NotPresent`.

## Application Compatibility & Session Lock

- Use a native Wayland application that implements `zwp_text_input_manager_v3`.
  X11 applications are outside tessera's supported scope.
- Interaction Domain and `wp_security_context_v1` sandboxed applications may
  use `zwp_text_input_manager_v3`, while never seeing `zwp_input_method_manager_v2`
  or `zwp_virtual_keyboard_manager_v1`.
- While the session lock is active, hardware keystrokes bypass the input method
  keyboard grab, virtual keyboards are ignored, and IME popups are suppressed.

The protocol and capability-handoff decisions are recorded in
[ADR-0062](../adr/0062-wayland-input-method-v2-host-integration.md) and
[ADR-0307](../adr/0307-supervised-wayland-input-method-capability-handoff.md).
