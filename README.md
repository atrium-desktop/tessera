# Tessera

Tessera is a Wayland compositor and desktop shell for Linux. It combines a
Vulkan-first renderer, native shell surfaces, a standalone Settings
application, and scoped AI-agent workspaces behind explicit process and
security boundaries.

## Capabilities

- Vulkan rendering through the
  [Optics](https://github.com/ming2k/optics) stack
- Native Dock, Pivot launcher and search, Reel window switcher, Echo
  notifications, Aperture screen capture, Ink screen annotation, Control
  Center, and multi-workspace window management
- Extend or mirror physical displays, with automatic topology for a newly
  attached TV or monitor
- Multi-output session lock, staged idle policy, lock-before-sleep, and
  physical display power management
- Nested Wayland development and direct DRM/KMS presentation
- Versioned local IPC with a command-line client and desktop portal backend
- Isolated Agent Interaction Domains with cgroup and capability boundaries,
  observation-bound actions, scoped physical input mediation, and bounded in-memory Actor audit

## Quick Start

The safest first run is a nested session inside an existing Wayland desktop.
Tessera requires Rust 1.89 or later and the native build dependencies listed in
the [Getting Started tutorial](docs/tutorials/01-getting-started.md).

With Git, Python 3.11+, `readelf` and the native build tools installed,
run the nested launcher from the repository root.

```bash
./scripts/run-nested-session.sh
```

The first build downloads the pinned Optics release, checks its commit
against Cargo's lockfile and installs it under the user cache. The launcher
builds Tessera and its companion programs together in `release`. For a
debugger, use `--profile debug`. For a system installation or direct Cargo
commands, follow [Build and Run](docs/how-to/build-and-run.md).

Nested output is composited by the **outer** session. If the outer compositor
is an installed build older than the source tree, refresh artifacts can
originate there even when the nested compositor is correct. Validate damage or
pacing fixes on the direct DRM session (a spare VT), or restart the outer
session on the same build.

Run `./scripts/run-drm-session.sh --build-only` before switching to a spare
VT and `./scripts/run-drm-session.sh --no-build` after logging in there.
Each launcher isolates its state by checkout, binary directory and instance.
Query the nested session from a second terminal in the same checkout.

```bash
TESSERA_IPC_SOCKET="$(./scripts/run-nested-session.sh --print-ipc)" \
  "$(./scripts/run-nested-session.sh --print-bin-dir)/tessera" display
```

### How the C libraries are selected

Session launchers use the Cargo configuration in the current checkout.
By default they link the pinned Optics archives statically. System libraries
such as Vulkan and FreeType remain dynamic. With the local Optics Cargo
patch enabled, they compile the sibling Meson tree and link its shared
libraries in `release-fast`. A nearby `../optics` directory alone has no
effect. Use `./scripts/with-optics.sh cargo check --locked`
to run Cargo with the same native libraries. Plain Cargo commands use the
configuration and native libraries available in your shell.

Source-tree Cargo commands do not install systemd, D-Bus, portal, desktop, or
icon metadata. The D-Bus-activated portal backend is built from the
independent
[xdg-desktop-portal-atrium repository](https://github.com/atrium-desktop/xdg-desktop-portal-atrium)
and distributed as a compatibility-mapped optional package; the core
compositor runs without it. An installed core package can start the
compositor as a user service:

```bash
systemctl --user start --wait tessera.service
```

Greeters and TTY logins should use the `tessera-session` wrapper instead; it
additionally imports the login shell environment into `systemd --user` and
D-Bus before starting `tessera.service`.

## Controls

| Action | Shortcut or command |
|--------|---------------------|
| Open Applications | Click Applications or press `Super+Space` |
| Switch windows with Reel | Hold `Super`, press `Tab` to cycle, then release `Super` to focus |
| Open Settings | Press `Super+S`, then ⚙, or run `tessera-settings` |
| Lock the session | Press `Super+L` |
| Inspect compositor state | Run `tessera window` |

## Documentation

- [Documentation home](docs/index.md)
- [Getting Started](docs/tutorials/01-getting-started.md)
- [How to Build and Run Tessera](docs/how-to/build-and-run.md)
- [Daily-use guides](docs/how-to/index.md)
- [Configuration reference](docs/reference/config.md)
- [Architecture](docs/explanation/architecture.md)
- [Agent Workspaces](docs/how-to/ai-workspaces.md)

## License

Project source code is licensed under the [MIT License](LICENSE). The
bundled SVG cursor themes under `crates/tessera-assets/assets/cursors/` are original art maintained
in-tree and are MIT-licensed like the rest of the project.

[Project governance](docs/governance.md)
