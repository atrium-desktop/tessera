# tessera-shell-client

`tessera-shell-client` builds `tessera-shell`, the desktop shell process the
compositor supervises (ADR-0297). It presents the ordinary desktop chrome —
the Dock, Pivot, Dial with its tray, notification toasts,
system readings, the Skylight HUD and the battery barrier — on the compositor's
private `tessera_shell_v1` panel role.

## Responsibilities

- Connect through the anonymous Wayland endpoint the compositor passes in
  `WAYLAND_SOCKET`; that endpoint is the only credential for the panel role.
- Render the ordinary chrome crates (`tessera-shell-echo`, `tessera-shell-skylight`,
  and optional `tessera-shell-dock`, `tessera-shell-pivot`, `tessera-shell-dial`)
  hosted on `tessera-shell` on its own Vulkan device into one panel surface
  covering the primary output, and unmap it whenever no component draws.
- Report the role state the compositor's policy follows: the input region,
  keyboard interactivity, the work-area reservation, the Dock's edge, minimize
  targets and backdrop shapes, all applied with the frame's commit.
- Read compositor state and act through the IPC socket under the
  `tessera-shell` scope; lock and power transitions go over the panel role.
- Own the Dock's persistent state (`$XDG_STATE_HOME/tessera/dock_state.json`),
  seeded from `[dock]` in the configuration, and discover applications and
  decode their icons for its own components.

## Build-Time Chrome Selection

The default `full-chrome` feature presents every ordinary component. Product
builds can disable it and select components; the compositor's key bindings
and hot zones for an absent component then do nothing.

| Feature | Component | Additional service |
|---------|-----------|--------------------|
| `chrome-dock` | Persistent application Dock | None |
| `chrome-pivot` | System intent and action surface (ADR-0151) | None |
| `chrome-dial` | Modal Dial | StatusNotifierItem tray host |

```bash
cargo build -p tessera-shell-client --no-default-features \
  --features chrome-dock,chrome-pivot
```

Notification toasts, system readings, the Skylight HUD and the battery barrier
are always present.

## Boundaries

The process never links the Wayland server, the platform backends, the
compositing engine or the composition root (`[INV-ARCH-178]`). Input and
work-area policy stay in the compositor: a stopped or crashed shell cannot
stall input, clients or presentation.

## Related Documentation

- [Shell client decision](../../docs/adr/0297-shell-client-panel-role-and-supervision.md)
- [Modular shell chrome crates](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)
- [Runtime ownership](../../docs/adr/0294-compositor-authority-and-restartable-desktop-shell.md)
- [Runtime verification contract](../../docs/dev/guides/verification/runtime-architecture.md)
