# How to Build and Run Tessera

Build Tessera from this source tree and start a session: first as a window
inside your existing Wayland desktop, then on the display hardware itself.
A distribution package that already ships Tessera needs none of this — start it
as described in [Start an installed session](#start-an-installed-session).

Run every command below from the Tessera repository root.

## Prerequisites

| Requirement | Why it is needed |
|-------------|------------------|
| Linux with a Vulkan 1.3 runtime and loader | The compositor renders through Optics `optics-gfx` |
| Rust 1.89 or newer | The workspace uses edition 2024; `rust-toolchain.toml` pins the exact compiler, so `rustup` selects it for you |
| Meson, Ninja, `pkg-config`, a C23 compiler, libclang, `slangc` (Slang 2026.17+), and `spirv-val` (SPIRV-Tools) | Meson builds Optics when no package is available; the shader tools are also required by Tessera's native shader crates (`build.rs` compiles them) |
| Wayland client libraries, xkbcommon, libinput, libseat | Nested-host and input integration |
| `libpng16`, `libturbojpeg`, `libwebp`, `librsvg-2.0` (>= 2.48), `cairo` development files | Screenshot encoding, wallpaper, theme assets, and cursors |

## Install the Optics native libraries

Tessera links three native libraries from the
[Optics](https://github.com/ming2k/optics) graphics stack: `optics-gfx`,
`optics-ui`, and `optics-text`. Install a distribution package that provides the
release this workspace pins, or build that release once from source:

```bash
git clone --branch "v0.0.99" --depth 1 \
  https://github.com/ming2k/optics.git ../optics
meson setup ../optics/build ../optics \
  -Dtests=false -Dbuildtype=debugoptimized
meson compile -C ../optics/build
sudo meson install -C ../optics/build
sudo ldconfig
pkg-config --modversion optics-gfx optics-ui optics-text optics-gfx-shaders
```

Each version printed by the last command must equal the release the workspace
pins (`v0.0.99` here; the `tag` on the `optics-gfx` dependency in `Cargo.toml` is
authoritative — move both together). Pre-1.0 the Rust bindings and the library
`SONAME` reject any other release instead of silently reading a different
descriptor layout.

## Build the source tree

Build the supervised companion binaries together with the compositor, using the
same profile you will run. Tessera looks for them as trusted siblings in the
directory of its own executable:

```bash
cargo build --locked --profile release-fast \
  -p tessera -p tessera-idle -p tessera-lock \
  -p tessera-network-system -p tessera-cast -p tessera-settings
```

`tessera-network-system` provides the `tessera-networkd` service and
`tessera-cast` provides `tessera-castd`. When they are missing, the matching
Control Center pages report the service as unavailable instead of showing stale
state. `tessera-settings` is the standalone Settings application; when that
binary comes from a different build directory than the compositor, the session
opens it read-only until its path is allowlisted.

### Build one binary

The command above is the shortest path to a complete session, not a prerequisite
for working on one process. Each companion is an independent Cargo package, so
`cargo build -p <package>` builds only that package and its dependencies. Keep
the profile identical to the compositor that will spawn it: siblings are resolved
as `current_exe().with_file_name(name)`, so a `dev` binary in `target/debug`
never replaces a `release-fast` sibling in `target/release-fast`.

| Binary | Package | Build only this package |
|--------|---------|-------------------------|
| `tessera` | `tessera` | `cargo build --locked --profile release-fast -p tessera` |
| `tessera-idle` | `tessera-idle` | `cargo build --locked --profile release-fast -p tessera-idle` |
| `tessera-lock` | `tessera-lock` | `cargo build --locked --profile release-fast -p tessera-lock` |
| `tessera-networkd` | `tessera-network-system` | `cargo build --locked --profile release-fast -p tessera-network-system` |
| `tessera-castd` | `tessera-cast` | `cargo build --locked --profile release-fast -p tessera-cast` |
| `tessera-settings` | `tessera-settings` | `cargo build --locked --profile release-fast -p tessera-settings` |

`tessera-cast` builds both the `tessera-cast` diagnostic CLI and
`tessera-castd`; `--bin` selects one when running it. The contributor
previews (`lock-preview` and `settings-preview`) are Cargo examples and are
never built or installed by these commands.

A missing sibling is a supported state, not a build failure: the Control Center
reports that service as unavailable. Build the other packages when you need a
complete session; build one package when you are changing or debugging that
process. Running the binary directly is also possible for the services that do
not need the compositor:

```bash
# Network service with its in-memory backend, on a private socket.
cargo run --locked -p tessera-network-system --bin tessera-networkd -- \
  --backend mock --socket "$XDG_RUNTIME_DIR/tessera-dev/sockets/tessera-networkd.sock"

# Cast service with the test pattern instead of a portal capture.
cargo run --locked -p tessera-cast --bin tessera-castd -- \
  --source pattern --socket "$XDG_RUNTIME_DIR/tessera-dev/sockets/tessera-castd.sock"
```

Create `$XDG_RUNTIME_DIR/tessera-dev/sockets` first. A session's own daemons use
the default sockets beside `tessera.sock`; the private path lets a manual run
coexist with a live session without an address-in-use failure, but the live
compositor will not connect to it.

## Start a session in a window

Open a terminal inside your existing Wayland desktop (GNOME, KDE, Sway,
Hyprland, …) and run:

```bash
cargo run --locked --profile release-fast -p tessera
```

With the default `TESSERA_BACKEND=auto`, an inherited `$WAYLAND_DISPLAY`
presents Tessera as a normal window of the host desktop. The host still owns
your monitors and its global shortcuts; Tessera receives input while its window
is focused and manages its own outputs, workspaces, and clients inside it.

Use the `release-fast` profile for anything you will actually look at, and for
`perf` or a panic backtrace: it runs the release codegen contract without
ThinLTO relinks, so it rebuilds quickly and still holds a 120 Hz 5 MP frame
budget, and it keeps symbol names and line tables instead of stripping them.
The default `dev` profile is tuned for edit-compile latency and cannot hold the
budget. Set `TESSERA_BACKEND=nested` to force this path when a test must fail
instead of falling back to hardware.

The window is composited by the **outer** session, so a stale region or a
missed frame can originate there even when Tessera is correct. Confirm damage
and pacing behavior on a hardware session.

## Start on the display hardware

Build the release binaries while the graphical session is still available, so
compiler latency and failures stay outside the hardware session:

```bash
cargo build --locked --release \
  -p tessera -p tessera-idle -p tessera-lock \
  -p tessera-network-system -p tessera-cast -p tessera-settings
```

Then switch to a free TTY (`Ctrl+Alt+F3`), log in as your normal user, change to
the repository root, and run:

```bash
TESSERA_BACKEND=drm RUST_LOG=info target/release/tessera
```

A direct session needs a seat manager (`seatd` or `logind`) and permission to
open `/dev/dri/cardN`, normally through your user's `seat` group membership —
not root. The [bare-metal guide](bare-metal-drm.md) covers seat setup, display
and topology configuration, and the first-run smoke checklist.

## Install the session

### Install from this checkout

```bash
./scripts/install.sh
```

Run it as your normal user, never as root: Cargo builds unprivileged with the
Optics archives linked statically into every binary, and the script uses `sudo`
only to install the resulting files. It needs either a sibling `../optics`
checkout or system-installed static Optics archives, and it stops with the
missing dependency list before touching the system. It writes the compositor,
the first-party applications, the `tessera-session` wrapper, the systemd user
units, and the desktop entries into the system prefix, so later sessions need
no `cargo run`.

### Start an installed session

An installed core package starts the compositor as a systemd user service and
installs the session metadata that a source-tree run does not:

```bash
systemctl --user start --wait tessera.service
```

Greeters and TTY logins should use the `tessera-session` wrapper instead: it
also manages the login environment and the `graphical-session.target`
lifecycle.

## Stop the session

- Windowed session: close the window, or press `Ctrl+C` in the terminal that
  started it.
- Hardware session: run `tessera quit`, or press `Super+Ctrl+Q` (the alternate
  binding is `Super+Shift+Return`). Tessera disables its outputs, releases the
  seat and DRM device, and returns to the TTY.
- Inspect a running session from another terminal:

  ```bash
  cargo run --locked -p tessera -- display
  cargo run --locked -p tessera -- window
  ```

  The [command-line reference](../reference/cli.md) lists the remaining
  management commands.

## If it does not start

| Symptom | First check |
|---------|-------------|
| `cannot connect to host Wayland display` | `$WAYLAND_DISPLAY` is unset or points at no compositor; start from a terminal inside a Wayland session, or use the DRM backend from a TTY |
| `$XDG_RUNTIME_DIR is unset` | Log in through PAM/logind; never create a shared runtime directory under `/tmp` |
| Missing an `optics-gfx`, `optics-ui`, or `optics-text` pkg-config file | Install the matching Optics release, or point `PKG_CONFIG_PATH` at its `.pc` files |
| `error while loading shared libraries: liboptics_gfx*.so` | Run `sudo ldconfig` after installing Optics, or configure the loader cache for your prefix |
| Building Optics fails because `slangc` is not found | Install Slang 2026.17+ (a recent Vulkan SDK bundles it) and put `slangc` on `PATH` |
| Building Optics fails because `spirv-val` is not found | Install SPIRV-Tools (`spirv-tools` on Debian/Ubuntu and Arch); Optics v0.0.99 validates every shader artifact |
| Control Center reports the network or casting service as unavailable | The sibling `tessera-networkd` / `tessera-castd` is not built beside the compositor; rebuild them with the command in [Build the source tree](#build-the-source-tree) |
| `tessera.sock` is already in use, or startup logs `AuditError::Locked` | Another Tessera session of the same user already owns the session state; stop it first, or give this instance its own socket path as described in the [IPC reference](../reference/ipc.md#socket-path) |
| Black screen from a hardware session | Check the modifier intersection in the log, and on a hybrid-GPU machine select the other card with `TESSERA_DRM_DEVICE` |
| `cannot create a Vulkan renderer for KMS device` | The selected card has no matching Vulkan physical device; install the ICD for that GPU |

The [rendering reference](../reference/rendering.md) explains what the startup
log reports about presentation paths, planes, and formats.
