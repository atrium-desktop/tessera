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
| PipeWire 0.3.50+ development headers (libpipewire-0.3-dev) | Native system sound playback and the `tessera-cast-capture` DMA-BUF capture helper. The session can run without a sound server. |
| `libva-dev`, `libdrm-dev`, `libavcodec-dev`, `libavutil-dev`, `libswscale-dev` | Optional — only required when building `tessera-cast-capture` (Miracast DMA-BUF or mapped RGB to VA-API H.264; [ADR-0338](../adr/0338-optional-miracast-module.md)) |
| Wayland client libraries, xkbcommon, libinput, libseat | Nested-host and input integration |
| XKB keyboard layouts and X11 locale Compose tables | Dead keys and Compose sequences in the Wayland shell and settings client |
| `libpng16`, `libturbojpeg`, `libwebp`, `librsvg-2.0` (>= 2.48), `cairo` development files | Screenshot encoding, wallpaper, theme assets, and cursors |

## Run from a checkout

For an isolated session, install Git, Python 3.11+ and `readelf` alongside
the native build tools above. Run the nested launcher in a Wayland session
or prebuild for a spare Linux VT.

```bash
./scripts/run-nested-session.sh
# Alternatively, build in the graphical session, then log in on a spare VT.
./scripts/run-drm-session.sh --build-only
# On that VT, from the same checkout:
./scripts/run-drm-session.sh --no-build
```

On a standard checkout the launchers fetch the Optics tag pinned in
`Cargo.toml`, check the commit against `Cargo.lock`, and build the native
libraries with Meson in release mode. They reuse a private installation in
`${XDG_CACHE_HOME:-$HOME/.cache}/tessera/optics`. No system installation
is required for these launchers. The session binaries link Optics statically
and use Cargo's `release` profile. A worktree with a local Cargo patch uses
its patched Optics sources, dynamic linking and `release-fast`.

After changing code, dependencies or any companion executable, rebuild
before using `--no-build`. To run independent nested sessions in one
checkout, pass a different `--instance NAME` to each. Pass the same name to
`--print-ipc` to locate the corresponding socket.

For Cargo commands, `./scripts/with-optics.sh cargo check --locked`
uses the same native libraries without changing your shell environment.
The following installation steps apply to plain Cargo commands and packaging.

## Install the Optics native libraries

Tessera links three native libraries from the
[Optics](https://github.com/ming2k/optics) graphics stack: `optics-gfx`,
`optics-ui`, and `optics-text`. Install a distribution package that provides the
release this workspace pins, or build that release once from source:

```bash
git clone --branch "v0.0.119" --depth 1 \
  https://github.com/ming2k/optics.git ../optics
meson setup ../optics/build ../optics \
  -Dtests=false -Dbuildtype=debugoptimized
meson compile -C ../optics/build
sudo meson install -C ../optics/build
sudo ldconfig
pkg-config --modversion optics-gfx optics-ui optics-text
```

Each version printed by the last command must equal the release the workspace
pins (`v0.0.119` here; the `tag` on the `optics-gfx` dependency in `Cargo.toml` is
authoritative — move both together). Pre-1.0 the Rust bindings and the library
`SONAME` reject any other release instead of silently reading a different
descriptor layout.

## Build the source tree

Build the supervised companion binaries together with the compositor, using the
same profile you will run. Tessera looks for them as trusted siblings in the
directory of its own executable:

```bash
cargo build --locked --profile release-fast \
  -p tessera -p tessera-shell-client -p tessera-idle -p tessera-lock \
  -p tessera-network-system -p tessera-bluetooth-system -p tessera-settings -p tessera-mcp -p tessera-nora
```

`tessera-shell-client` provides `tessera-shell` (the supervised desktop shell),
`tessera-network-system` provides `tessera-networkd`, and
`tessera-bluetooth-system` provides `tessera-bluetoothd`. When a
service is missing, the matching Control Center page reports it as unavailable
instead of showing stale state. `tessera-settings` is the standalone Settings
application; the compositor admits a sibling `tessera-settings` in its own
directory after ownership and mode verification, while a binary from a different
directory must be allowlisted in `[ipc.scope_executables]` to open writable.

Miracast (`tessera-cast` / `tessera-cast-capture`) is an optional compile-time
module ([ADR-0338](../adr/0338-optional-miracast-module.md)) excluded from
default builds and default installs. To opt in, enable the `miracast` feature on
`tessera` and `tessera-settings` and build the casting companion packages:

```bash
cargo build --locked --profile release-fast -p tessera -p tessera-settings --features miracast
cargo build --locked --profile release-fast -p tessera-cast -p tessera-cast-capture
```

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
| `tessera-shell` | `tessera-shell-client` | `cargo build --locked --profile release-fast -p tessera-shell-client` |
| `tessera-idle` | `tessera-idle` | `cargo build --locked --profile release-fast -p tessera-idle` |
| `tessera-lock` | `tessera-lock` | `cargo build --locked --profile release-fast -p tessera-lock` |
| `tessera-networkd` | `tessera-network-system` | `cargo build --locked --profile release-fast -p tessera-network-system` |
| `tessera-bluetoothd` | `tessera-bluetooth-system` | `cargo build --locked --profile release-fast -p tessera-bluetooth-system` |
| `tessera-cast` / `tessera-castd` / `tessera-cast-capture` | `tessera-cast`, `tessera-cast-capture` | `cargo build --locked --profile release-fast -p tessera-cast -p tessera-cast-capture` |
| `tessera-settings` | `tessera-settings` | `cargo build --locked --profile release-fast -p tessera-settings` |
| `tessera-mcp` | `tessera-mcp` | `cargo build --locked --profile release-fast -p tessera-mcp` |
| `tessera-nora` | `tessera-nora` | `cargo build --locked --profile release-fast -p tessera-nora` |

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
cargo build --locked --release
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

## Install Manifest

Install Tessera through a distribution package (or stage into `DESTDIR` for a
package recipe) rather than running an ad-hoc root script against `/usr`.
Release builds (`cargo build --locked --release`) link the Optics
archives statically by default (pass `OPTICS_DYNAMIC=1` when packaging against
shared system Optics libraries) and ship stripped binaries.

Upgrade or roll back `tessera` and `tessera-shell` together while the desktop
session is stopped. Panel protocol version 5 preserves earlier request
numbers. An older peer uses simple rounded backdrops and lacks the
notification history command. The compositor ignores the retired live
preview request. If you install `tessera-mcp`, include it in the same upgrade. [Computer use](../reference/tessera-mcp.md)
requires native IPC 40.

The canonical logical prefix is `/usr`. The machine-readable install contract
lives in `data/manifest.toml` (ADR-0311); files under `data/` are grouped by
function, and `.in` templates (such as `data/systemd/user/tessera.service.in`)
expand `@bindir@` and other GNU/systemd directory variables at staging time.

After `cargo build --locked --release`, stage the default package (or
individual components via `COMPONENTS=core,agent,casting`) into `DESTDIR`:

```bash
make install DESTDIR="$pkgdir" PREFIX=/usr SYSCONFDIR=/etc
```

`DESTDIR` is required; `make install` and `cargo run --locked -p xtask -- install`
never write directly into `/` or `~/.local`. By default, staging installs the
`core` and `agent` components; pass `COMPONENTS=casting` or `COMPONENTS=all` to
include the optional Miracast binaries. Pass `make install-data DESTDIR=...`
(or `--data-only`) to stage only `data/` and `LICENSE` without compiled binaries.

| Source | Destination | Component |
|--------|-------------|-----------|
| `target/release/tessera` | `/usr/bin/tessera` | core |
| `target/release/tessera-idle` | `/usr/bin/tessera-idle` | core |
| `target/release/tessera-lock` | `/usr/bin/tessera-lock` | core |
| `target/release/tessera-settings` | `/usr/bin/tessera-settings` | core |
| `target/release/tessera-shell` | `/usr/bin/tessera-shell` | core |
| `target/release/tessera-mcp` | `/usr/bin/tessera-mcp` | agent |
| `target/release/tessera-nora` | `/usr/bin/tessera-nora` | agent |
| `target/release/tessera-networkd` | `/usr/bin/tessera-networkd` | core |
| `target/release/tessera-bluetoothd` | `/usr/bin/tessera-bluetoothd` | core |
| `target/release/tessera-cast` | `/usr/bin/tessera-cast` | casting |
| `target/release/tessera-castd` | `/usr/bin/tessera-castd` | casting |
| `target/release/tessera-cast-capture` | `/usr/bin/tessera-cast-capture` | casting |
| `data/bin/tessera-session` | `/usr/bin/tessera-session` | core |
| `data/systemd/user/tessera.service.in` | `/usr/lib/systemd/user/tessera.service` | core |
| `data/systemd/user/tessera-shutdown.target` | `/usr/lib/systemd/user/tessera-shutdown.target` | core |
| `data/systemd/user/session.slice.d/50-tessera-compositor.conf` | `/usr/lib/systemd/user/session.slice.d/50-tessera-compositor.conf` | core |
| `data/systemd/system/user.slice.d/50-tessera-compositor-memory.conf` | `/usr/lib/systemd/system/user.slice.d/50-tessera-compositor-memory.conf` | core |
| `data/systemd/system/user-.slice.d/50-tessera-compositor-memory.conf` | `/usr/lib/systemd/system/user-.slice.d/50-tessera-compositor-memory.conf` | core |
| `data/systemd/system/user@.service.d/50-tessera-compositor-limits.conf` | `/usr/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf` | core |
| `data/applications/com.hihusky.Tessera.Settings.desktop` | `/usr/share/applications/com.hihusky.Tessera.Settings.desktop` | core |
| `data/avatars/default/NOTICE` | `/usr/share/tessera/avatars/default/NOTICE` | core |
| `data/avatars/default/avatar.vrm` | `/usr/share/tessera/avatars/default/avatar.vrm` | core |
| `data/avatars/default/motions/actions/greeting.vrma` | `/usr/share/tessera/avatars/default/motions/actions/greeting.vrma` | core |
| `data/avatars/default/motions/idle/breathe.vrma` | `/usr/share/tessera/avatars/default/motions/idle/breathe.vrma` | core |
| `data/icons/hicolor/scalable/apps/com.hihusky.Tessera.Settings.svg` | `/usr/share/icons/hicolor/scalable/apps/com.hihusky.Tessera.Settings.svg` | core |
| `data/pam/tessera-lock` | `/etc/pam.d/tessera-lock` | core |
| `LICENSE` | `/usr/share/licenses/tessera/LICENSE` | core |

Notes for packagers and system installs:

- **Scheduling, CPU weight, and memory-reclaim drop-ins**:
  `data/systemd/system/user@.service.d/50-tessera-compositor-limits.conf`
  raises `RLIMIT_RTPRIO` / `RLIMIT_NICE` / `RLIMIT_MEMLOCK` (bounded to `512M`
  instead of `infinity`) and installs a `LimitRTTIME=2000000` (2 s) realtime
  spin safety net on the systemd user manager so the frame loop runs at bounded
  realtime priority (`SCHED_RR`) without root or `rtkit`, while feeders and
  `tessera-shell` receive `nice -5` (ADR-0280, ADR-0306). Because cgroup v2
  evaluates `cpu.weight` only among siblings of the same parent and clamps
  `memory.low` to the minimum across every ancestor,
  `data/systemd/user/session.slice.d/50-tessera-compositor.conf` sets
  both `CPUWeight=1000` (10:1 over sibling `app.slice`) and `MemoryLow=256M`,
  while the companion `50-tessera-compositor-memory.conf` drop-ins under
  `user.slice.d` and `user-.slice.d` propagate `MemoryLow=256M` down from the
  root of the user cgroup tree (ADR-0305, ADR-0306). Reload systemd
  (`sudo systemctl daemon-reload && systemctl --user daemon-reload`) and start a
  new user session for changes to take effect.
- **Hardware GPU preemption (`CAP_SYS_NICE`)**: Linux DRM Vulkan drivers
  (AMDGPU, i915/Xe, NVIDIA) gate `VK_QUEUE_GLOBAL_PRIORITY_HIGH`/`REALTIME` on
  `CAP_SYS_NICE`, not on `RLIMIT_RTPRIO`. Grant narrow file capabilities at
  package post-install time (use **`+ep`**, never `+eip`, and never
  `AmbientCapabilities` on `user@.service`, which would leak privilege into user
  apps and break `bwrap`/Flatpak):

  ```bash
  sudo setcap cap_sys_nice+ep /usr/bin/tessera
  # Optional: allow the supervised desktop shell to preempt heavy 3D apps too.
  sudo setcap cap_sys_nice+ep /usr/bin/tessera-shell
  ```

  Both binaries consume `CAP_SYS_NICE` only during early startup (`vkCreateDevice`
  and frame-thread elevation) and permanently clear all Effective, Permitted,
  Inheritable, and Ambient capabilities via `capset(2)` before spawning worker
  threads, publishing sockets, or forking children (ADR-0305); one-shot CLI
  subcommands (`tessera display`, `tessera window`, …) drop it immediately.
  Because file capabilities activate kernel `AT_SECURE=1`, glibc ignores
  `LD_LIBRARY_PATH`/`LD_PRELOAD` and the Vulkan loader ignores
  `VK_ICD_FILENAMES`/`VK_LAYER_PATH`: install shared Optics libraries into a
  standard `ldconfig` path when using `OPTICS_DYNAMIC=1`, and keep development
  binaries under `target/` un-capped so debugging layers work normally.
- **Keep `Delegate=cpu memory pids`** in `tessera.service` for Interaction
  Domain sandboxing, and keep `/etc/pam.d/tessera-lock` so screen unlock
  authenticates through PAM.
- **Portal companion**: install the matching
  [xdg-desktop-portal-atrium](https://github.com/atrium-desktop/xdg-desktop-portal-atrium)
  package separately for screenshots, screen sharing, and Settings portal
  integration.

### Post-install validation

Verify the installed systemd units, confirm the file capability is narrow
(`+ep`), and confirm a newly started session receives the delegated scheduling
limits (`Max realtime priority 50`, `Max nice priority 35`, `Max locked memory
536870912`, `Max realtime timeout 1000000` after `tessera` tightens the 2 s
user-manager ceiling), has zero residual capabilities after startup
(`CapEff`/`CapPrm`/`CapInh` all `0000000000000000`), lets the shell claim its
IPC scope (no `built-in scope 'tessera-shell' claim refused` in the journal),
gives `session.slice`
`cpu.weight=1000` against `app.slice`, and propagates `memory.low` across the
full cgroup v2 ancestor chain:

```bash
systemd-analyze --user verify session.slice tessera.service tessera-shutdown.target
systemd-analyze verify user.slice "user-$(id -u).slice" "user@$(id -u).service"
getcap /usr/bin/tessera /usr/bin/tessera-shell
grep -E 'Max realtime priority|Max nice priority|Max locked memory|Max realtime timeout' \
  "/proc/$(pgrep -x tessera)/limits"
grep -E '^Cap(Inh|Prm|Eff|Amb):' "/proc/$(pgrep -x tessera)/status"
readlink "/proc/$(pgrep -x tessera-shell)/exe"   # must print /usr/bin/tessera-shell
journalctl --user -u tessera.service -b | grep -c "claim refused"   # must print 0
cat "/sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service/session.slice/cpu.weight"
for dir in /sys/fs/cgroup/user.slice \
  "/sys/fs/cgroup/user.slice/user-$(id -u).slice" \
  "/sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service" \
  "/sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service/session.slice"; do
  printf '%s: memory.low=%s\n' "$dir" "$(cat "$dir/memory.low")"
done
```

For every locale in the desktop image, check the Compose table from a
normal user session. For example, with the xkbcommon tools installed, run
`xkbcli compile-compose --locale en_US.UTF-8 --test`. If it fails with
`XKB-679`, include your distribution's X11 locale data in the image.
The usual directory is `/usr/share/X11/locale`. A custom prefix can provide
`XLOCALEDIR` pointing to the directory containing `compose.dir`, the locale
aliases and the tables. Confirm that a dead acute followed by `e` produces
`é` with a layout that supports dead keys.

### Start an installed session

An installed core package starts the compositor as a systemd user service and
installs the session metadata that a source-tree run does not:

```bash
systemctl --user start --wait tessera.service
```

Greeters and TTY logins should use the `tessera-session` wrapper instead: it
additionally imports the login shell environment into `systemd --user` and
D-Bus before starting `tessera.service`.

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
| Building Optics fails because `spirv-val` is not found | Install SPIRV-Tools (`spirv-tools` on Debian/Ubuntu and Arch); Optics `v0.0.119` validates every shader artifact |
| Control Center reports the network or Bluetooth service as unavailable (or casting when built with `--features miracast`) | The sibling `tessera-networkd`, `tessera-bluetoothd` (or optional `tessera-castd`) is not built beside the compositor; rebuild it with the command in [Build the source tree](#build-the-source-tree) |
| `tessera.sock` is already in use, or startup logs `AuditError::Locked` | Another Tessera session of the same user already owns the session state; stop it first, or give this instance its own socket path as described in the [IPC reference](../reference/ipc.md#socket-path) |
| Black screen from a hardware session | Check the modifier intersection in the log, and on a hybrid-GPU machine select the other card with `TESSERA_DRM_DEVICE` |
| `cannot create a Vulkan renderer for KMS device` | The selected card has no matching Vulkan physical device; install the ICD for that GPU |

The [rendering reference](../reference/rendering.md) explains what the startup
log reports about presentation paths, planes, and formats.
