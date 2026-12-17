# Getting Started with Tessera

This tutorial builds Tessera, starts a nested compositor, opens the Control
Center and Settings, and queries compositor state.
Run every command from the Tessera repository root inside an existing Wayland
session.

## Prerequisites

The nested launcher needs the following tools and development files.

- Rust 1.89 or later, Git, Python 3.11+ and `readelf`
- Meson, Ninja, `pkg-config`, a C23 compiler, libclang, `slangc` (Slang
  2026.17+), and `spirv-val` from SPIRV-Tools
- Vulkan, Wayland, xkbcommon, libinput, libseat, PipeWire 0.3.50+ (`libpipewire-0.3-dev`),
  `libpng16`, `libturbojpeg`, `libwebp`, `librsvg-2.0` (>= 2.48), and `cairo` development files

The independently sourced
[xdg-desktop-portal-atrium](https://github.com/atrium-desktop/xdg-desktop-portal-atrium)
also uses PipeWire and SPA development files. The nested
compositor tutorial does not clone, build, or install that package.

## Start the Nested Compositor

```bash
./scripts/run-nested-session.sh
```

The launcher builds Tessera and its companion programs together. On a
standard checkout, the first build downloads the pinned Optics release,
verifies its commit and installs it in your user cache. Subsequent runs
reuse that installation. The default Cargo profile is `release`. A worktree
with the local Optics patch uses the sibling shared libraries and
`release-fast`.

The nested window has its own configuration, data, state and IPC socket.
To start the same build again without compiling, run
`./scripts/run-nested-session.sh --no-build`.

## Open the Control Center and Settings

The launcher opens the Control Center by default. Click its ⚙ button to
open Settings. The launcher authorizes the matching Settings executable
in the nested session's isolated configuration. To start with the desktop
alone, run `TESSERA_PREVIEW= ./scripts/run-nested-session.sh`.

## Query Compositor State

From a second terminal in the same checkout, ask the launcher for the
socket and executables. Use the same profile and instance if you set them.

```bash
socket=$(./scripts/run-nested-session.sh --print-ipc)
bin=$(./scripts/run-nested-session.sh --print-bin-dir)
TESSERA_IPC_SOCKET="$socket" "$bin/tessera" display
TESSERA_IPC_SOCKET="$socket" "$bin/tessera" window
```

Both commands print state from the nested compositor. Stop Tessera with
`Ctrl+C` in the first terminal.

## Next Steps

- Read [How to Build and Run Tessera](../how-to/build-and-run.md) for the
  profiles, companion binaries, and installation behind the commands above.
- Use the [daily-use guides](../how-to/index.md) for window management,
  configuration, and display setup.
- Read the [Architecture](../explanation/architecture.md) for the component
  and security model.
