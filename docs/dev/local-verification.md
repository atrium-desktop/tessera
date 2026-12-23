# Local Verification

Start a Tessera session from a source checkout, reproduce a change, and check
its behavior by hand. See [Setup](setup.md) for build prerequisites.

| What to check | Where to start |
| :--- | :--- |
| An individual UI surface or visual state | [Surface previews](verification/previews.md) |
| Shell behavior, configuration, or Wayland client interaction | [Start an isolated nested session](#1-start-a-session) |
| Physical output, KMS, or input devices | [VT/DRM verification](verification/vt-drm-verification.md) |
| Behavior that depends on the installed session, portals, or service limits | [Use a live systemd session](#against-the-live-systemd-session-user-drop-in) |

After starting the session, follow [Verify a Change](#2-verify-a-change).
See [Automated Testing Standards](standards/testing.md) for test commands.

---

## 1. Start a Session

Pick the launch mode that matches what you are testing:

| Mode | Isolation | Real DRM + `SCHED_FIFO` | Best for |
| :--- | :--- | :--- | :--- |
| `./scripts/run-nested-session.sh` | Isolated config, data, IPC | No (windowed) | Fast UI, layout, and shell iteration |
| `./scripts/run-drm-session.sh` | Isolated config, data, IPC, D-Bus | DRM on spare VT | Bare-metal KMS/rendering checks without touching your main desktop |
| `./scripts/use-systemd-session.sh` ([user drop-in](#against-the-live-systemd-session-user-drop-in)) | None (live host session) | Yes (full `tessera.service` grants) | Real-world pacing, scheduling, compile-load, and portal/D-Bus testing without modifying `/usr` or using `sudo` |

### With the development wrappers

The wrappers isolate the session and build all companion binaries together.
[Session builds](setup.md#session-builds) use the locked remote release by
default and switch to the dynamic Meson build with the local Cargo patch.
`--profile` and `TESSERA_DEV_PROFILE` override only the Cargo profile.
`--no-build` checks the build record, source and binary hashes, and Optics
linkage without running Cargo, Meson or Git. After changing source files,
the dependency graph, a shared Optics library or a companion binary, rerun `--build-only`. A raw
Cargo build alone does not create the session record.

```bash
./scripts/run-nested-session.sh                 # window inside the current desktop
./scripts/run-nested-session.sh --build-only    # compile and record a session build
./scripts/run-nested-session.sh --no-build      # launch the verified binaries
./scripts/run-nested-session.sh --profile debug # use a debugger
./scripts/run-drm-session.sh                    # direct DRM/KMS on a spare VT
```

The [session launcher](../../scripts/lib/session.py) derives a private
directory under `$XDG_RUNTIME_DIR` from the user, worktree, binary directory,
backend and instance. This directory holds the IPC socket and isolated XDG
config, data and state. The runtime directory is temporary. The launcher
authorizes the matching Settings binary in a new configuration and leaves
existing files untouched. Explicit `TESSERA_DEV_CONFIG_HOME`,
`TESSERA_DEV_DATA_HOME`, `TESSERA_DEV_STATE_HOME` and `TESSERA_DEV_IPC_SOCKET`
paths take precedence. Give each session its own overrides. The launcher
reserves the IPC directory until exit, since Settings and idle use fixed
socket names beside the compositor socket. Two sessions sharing that
directory conflict even if their compositor socket names differ.

The default instance is `default` for nested sessions and the current VT
(e.g. `tty3`) for DRM. Set `--instance NAME` or `TESSERA_DEV_INSTANCE` for
parallel sessions. Use the same checkout, target, profile and instance
when locating a session from another terminal.

```bash
./scripts/run-nested-session.sh --print-ipc
./scripts/run-drm-session.sh --instance tty3 --print-ipc
./scripts/run-nested-session.sh --print-bin-dir
```

Nested sessions open the Control Center by default. Set `TESSERA_PREVIEW=`
to disable it, or to `skylight`, `pivot`, `vista` or `reel` to open that
surface instead. DRM uses a private D-Bus session when `dbus-run-session`
is available. Set `TESSERA_DEV_DBUS_RUN_SESSION=0` to keep the host bus.

### Without the wrappers

```bash
cargo run --locked -p tessera
```

The default `TESSERA_BACKEND=auto` presents nested when `$WAYLAND_DISPLAY` is
set and drives DRM/KMS directly on a bare TTY. Force one path with
`TESSERA_BACKEND=nested` or `TESSERA_BACKEND=drm` when a test must not fall
back.

`cargo run -p tessera` builds only the compositor. Companion services it cannot
find report unavailable (see [Work on One Process](#4-work-on-one-process)).

When the host session is itself Tessera, a second compositor contends for two
pieces of global state: the session IPC socket and the persistent
principal/grant stores. Give it its own paths:

```bash
mkdir -p /tmp/tessera-dev/config /tmp/tessera-dev/data
TESSERA_BACKEND=nested \
XDG_CONFIG_HOME=/tmp/tessera-dev/config \
XDG_DATA_HOME=/tmp/tessera-dev/data \
XDG_DATA_DIRS=$HOME/.local/share:/usr/local/share:/usr/share \
TESSERA_IPC_SOCKET=/tmp/tessera-dev/tessera.sock \
  cargo run --locked --profile release-fast -p tessera
```

- `TESSERA_IPC_SOCKET` must be absolute. Without it, the nested process logs an
  address-in-use warning, runs without IPC, and starts no supervised idle
  coordinator.
- `XDG_DATA_HOME` keeps the audit store separate; sharing it fails with
  `AuditError::Locked`.
- `XDG_DATA_DIRS` keeps your user share visible, so avatars, icons, and
  application entries stay discoverable.

The full variable reference is
[Development Environment Variables](environment-variables.md).

### Against the live systemd session (user drop-in)

When you need to test a workspace build inside your **real** daily session —
preserving your actual `~/.config/tessera/config.toml`, D-Bus/portal services,
and the system-granted `LimitRTPRIO` / `LimitNICE` / `LimitMEMLOCK` / `LimitRTTIME` limits of
`tessera.service` without installing to `/usr` or using `sudo` — use
`scripts/use-systemd-session.sh` to manage a user-level systemd drop-in.

#### Enable the override

```bash
./scripts/use-systemd-session.sh                     # build and point tessera.service at this tree
./scripts/use-systemd-session.sh --profile release-fast  # keep symbols for profiling
./scripts/use-systemd-session.sh --runtime           # optional: write to tmpfs (auto-cleared on reboot)
./scripts/use-systemd-session.sh --status            # check active override, ExecStart, and live exe
```

The script builds `tessera` together with its default supervised siblings
(`tessera-shell`, `tessera-idle`, `tessera-lock`, `tessera-settings`,
`tessera-networkd`, `tessera-bluetoothd`, `tessera-mcp`, `tessera-nora`) in one profile, writes
`~/.config/systemd/user/tessera.service.d/99-tessera-dev.conf` with an empty
leading `ExecStart=` followed by the checkout's `tessera` binary, and runs
`systemctl --user daemon-reload`.

Log out of the current graphical session and sign back in through your greeter
(`greetd` / TTY login). Do **not** run `systemctl --user restart
tessera.service` from inside the active desktop — restarting the compositor
closes every open window. Subsequent rebuilds take effect on the next login
without editing the drop-in again.

#### Disable and roll back

Remove the drop-in and reload the user manager to return to `/usr/bin/tessera`:

```bash
./scripts/use-systemd-session.sh --revert
```

`--status` also warns if `/usr/bin/tessera` is newer than the active dev binary
so a system upgrade is never silently shadowed by a forgotten override.

If an experimental build fails to start from a greeter (`tty1`), switch to a
spare VT (`Ctrl+Alt+F2`), log in, run the two rollback commands above, and
switch back (`Ctrl+Alt+F1`) to sign in with the system binary.

---

## 2. Verify a Change

1. Pick a session from the table above. For a quick check of desktop and client
   behavior, run `./scripts/run-nested-session.sh` from the repository root and
   confirm that the compositor window appears. The wrapper opens Control Center
   by default. Set `TESSERA_PREVIEW=` for a plain desktop.
2. Identify the starting state, the action to take, and the expected result.
   For example, resize the outer nested window and check that the nested
   desktop adapts to the new size. If the change affects a client, use the
   [inner-client instructions](verification/manual-verification.md#5-scenario-3-inner-client-injection--protocol-checks)
   to open an application inside that session and repeat the check there.
3. Perform the check and compare the observed result with the expected one.
   When it differs, use the [logs and debugger](#5-debug) to investigate.
   After an edit, check [what reloads](#6-hot-reload) and repeat the same steps.
4. Record the build profile, session type, steps, and observed result when
   sharing the check. Include relevant hardware or configuration when it
   affects the outcome. Update the [Support Matrix](verification/support-matrix.md)
   when the run changes the recorded verification status.

Use the [nested smoke checklist](verification/manual-verification.md#8-30-second-smoke-checklist)
to check startup, shell interaction, resize, and shutdown. Stop a nested
session launched from a terminal with `Ctrl+C`.

---

## 3. Choose a Profile and a Command

### Profiles

| Profile | Shape | Use it for |
| :--- | :--- | :--- |
| `dev` (default) | `opt-level = 1`, line-tables-only debug info, incremental, 256 codegen units, dependencies at `opt-level = 1` | Edit-compile latency, and stepping in a debugger |
| `release-fast` | Inherits `release`'s `opt-level = 2`; `debug = "line-tables-only"`, `strip = "none"`, `lto = false`, 16 codegen units | Anything you judge by eye, and `perf`/backtrace evidence |
| `release` | `opt-level = 2`, thin LTO, one codegen unit, symbols stripped | Production performance; backtraces lose function names |

The `dev` profile cannot hold a 120 Hz 5 MP frame budget. A frame drop seen
under plain `cargo run` measures the profile, not the compositor (ADR-0206).

`release-fast` declares `strip = "none"` because Cargo inherits every
`[profile.release]` key, including its strip setting. Without that override the
debug info the profile requests never reaches the binary, and `perf` samples
and panic backtraces degrade to `??`. `cargo run --locked -p xtask --
check-profile` fails on that contradiction, on a shipping profile that stops
stripping, and on a diagnostic profile that re-enables LTO or drops to one
codegen unit (ADR-0279).

### Commands

Choose the narrowest command that answers the current question:

| Goal | Command |
| :--- | :--- |
| Check the crate being edited | `cargo check --locked -p tessera-shell` |
| Check executable integration | `cargo check --locked -p tessera` |
| Run the compositor for pacing or chrome work | `./scripts/run-nested-session.sh` |
| Build a production artifact | `cargo build --locked --release -p tessera` |
| Find the build critical path | `cargo build --locked --release -p tessera --timings` |
| Check the build-profile contract | `cargo run --locked -p xtask -- check-profile` |
| Regenerate the translated message tables after editing `crates/tessera-i18n/locales/` | `cargo run --locked -p xtask -- i18n --write` |
| Verify the committed message tables match the catalogs | `cargo run --locked -p xtask -- i18n` |

See [local test commands](standards/testing.md#local-test-commands) for
automated checks. `--timings` writes
`target/cargo-timings/cargo-timing.html`; read it before changing linker flags,
features, or crate boundaries.

In a linked worktree that carries the local Optics `[patch]` (a copied
`.cargo/optics-local.toml`), resolve the graph once **without** `--locked` and
keep the lockfile unstaged; see
[Local Worktree](local-worktree.md).

---

## 4. Work on One Process

The compositor supervises its first-party siblings as trusted binaries in its
own target directory. Every companion is a separate package. To work on one
process, build only its package, in the same profile as the running compositor:

| Binary | Package | Build just one |
| :--- | :--- | :--- |
| `tessera` | `tessera` | `cargo build --locked --profile release-fast -p tessera` |
| `tessera-shell` | `tessera-shell-client` | `cargo build --locked --profile release-fast -p tessera-shell-client` |
| `tessera-idle` | `tessera-idle` | `cargo build --locked --profile release-fast -p tessera-idle` |
| `tessera-lock` | `tessera-lock` | `cargo build --locked --profile release-fast -p tessera-lock` |
| `tessera-networkd` | `tessera-network-system` | `cargo build --locked --profile release-fast -p tessera-network-system` |
| `tessera-bluetoothd` | `tessera-bluetooth-system` | `cargo build --locked --profile release-fast -p tessera-bluetooth-system` |
| `tessera-castd` *(optional)* | `tessera-cast` | `cargo build --locked --profile release-fast -p tessera-cast` |
| `tessera-settings` | `tessera-settings` | `cargo build --locked --profile release-fast -p tessera-settings` |
| `tessera-mcp` | `tessera-mcp` | `cargo build --locked --profile release-fast -p tessera-mcp` |
| `tessera-nora` | `tessera-nora` | `cargo build --locked --profile release-fast -p tessera-nora` |

The default session set at once (excluding optional Miracast per
[ADR-0338](../adr/0338-optional-miracast-module.md)):

```bash
cargo build --locked --profile release-fast \
  -p tessera -p tessera-shell-client -p tessera-idle -p tessera-lock \
  -p tessera-network-system -p tessera-bluetooth-system -p tessera-settings -p tessera-mcp -p tessera-nora
```

`tessera-cast` builds both the `tessera-cast` diagnostic CLI and
`tessera-castd` when opting into Miracast (also enable `--features miracast` on
`tessera` and `tessera-settings`).

The compositor finds siblings by filename in its own directory, so the profile
must match: `target/debug/tessera-idle` is invisible to a `release-fast`
compositor. An absent sibling's service reports unavailable; the rest of the
session still starts.

### Idle and lock

`tessera-idle` and `tessera-lock` are Wayland clients of the running session,
and the compositor launches them itself. You cannot start them under a
debugger; attach to the running process instead.

In one terminal, start the session. It stays in the foreground:

```bash
./scripts/run-nested-session.sh
```

In a second terminal, attach to the newest `tessera-idle` process:

```bash
sudo rust-gdb -p "$(pgrep -n tessera-idle)"
```

`sudo` is needed on most distributions. Their default
`kernel.yama.ptrace_scope = 1` lets a debugger attach only to its own
children, and `tessera-idle` is a child of the compositor. Without it, the
attach fails with `Operation not permitted`. Check the setting with
`cat /proc/sys/kernel/yama/ptrace_scope`; at `0`, drop the `sudo`.

`tessera-lock` runs only while the screen is locked. Lock it first (`Super+L`,
or run `tessera-idle --lock-now` from the selected profile directory), then attach the same way:
`sudo rust-gdb -p "$(pgrep -n tessera-lock)"`.

For the lock screen's visual states, use the preview instead. It is faster and
cannot lock the real session:

```bash
cargo run --locked -p tessera-lock --example lock-preview -- --password 0000
```

### Network and cast daemons

`tessera-networkd` and `tessera-castd` run without a compositor. Point them at a
private socket directory, so a live session's daemons keep their default paths:

```bash
mkdir -p "$XDG_RUNTIME_DIR/tessera-dev/sockets"

# In-memory backend: exercises the protocol and Control Center projection
# without touching Kestrel or NetworkManager.
cargo run --locked -p tessera-network-system --bin tessera-networkd -- \
  --backend mock --socket "$XDG_RUNTIME_DIR/tessera-dev/sockets/tessera-networkd.sock"

# Test pattern instead of a ScreenCast portal capture.
cargo run --locked -p tessera-cast --bin tessera-castd -- \
  --source pattern --socket "$XDG_RUNTIME_DIR/tessera-dev/sockets/tessera-castd.sock"
```

### Settings

Settings needs a compositor and the IPC scope. Against a wrapper session:

```bash
bin=$(./scripts/run-nested-session.sh --print-bin-dir)
TESSERA_IPC_SOCKET="$(./scripts/run-nested-session.sh --print-ipc)" \
  "$bin/tessera-settings" display
```

Repeat any profile and instance options on the lookup commands. A different
executable may open read-only unless authorized by `[ipc.scope_executables]`.

To iterate on pages and layouts without a compositor, run the preview. It
drives the production window against an in-process mock IPC server:

```bash
cargo run --locked -p tessera-settings --example settings-preview -- \
  --preset multi-display display
```

Both previews are Cargo examples, never built by the commands above or
installed. [Previews](verification/previews.md) lists every option.

---

## 5. Debug

### Logs

The compositor logs through the `log` facade, with a `tracing` subscriber
installed by `tessera-env` (ADR-0079). `RUST_LOG` takes per-module directives:

```bash
RUST_LOG=debug cargo run --locked -p tessera
RUST_LOG="info,tessera_platform=debug" \
  cargo run --locked --profile release-fast -p tessera
RUST_LOG=warn TESSERA_LOG_FORMAT=json cargo run --locked -p tessera
```

A healthy nested start logs both roles:

```text
optics_gfx: device created for nested backend; ...
server: listening on WAYLAND_DISPLAY=wayland-N
dmabuf: v4 main device is Vulkan render node 226:128
```

See [Observability](observability.md) for the log seam and level policy.

### Frame timing and stall attribution

Query the compositor's rolling 256-frame timing ring, KMS bypass breakdown, and
recent watchdog stalls over IPC — aligned with client-sampled host CPU, Linux
PSI, memory, and GPU frequency/render-engine metrics (ADR-0292):

```bash
# Single snapshot (in-memory blackbox)
target/release/tessera system frame-stats

# Live watch (SSH or secondary monitor; optional interval in ms, default 1000)
target/release/tessera system frame-stats --watch 500

# Headless zero-window JSONL recording (preserves single-window direct scanout)
target/release/tessera system frame-stats --watch 500 --json > /tmp/tessera-trace.jsonl &
```

When a frame exceeds `compositor.scheduling.watchdog_ms`, the compositor also
logs the per-stage breakdown (`cursor`, `shell`, `acquire`, `render`, `submit`,
`commit`, `sync_wait`, `other`) along with the presentation path and flags:

```bash
journalctl --user -u tessera.service -b --no-pager \
  | grep -iE 'watchdog|lagging|too slow'
```

### A debugger

Build the `dev` profile and run it under the debugger with isolated paths.

```bash
./scripts/run-nested-session.sh --profile debug --build-only
runtime=$(mktemp -d "$XDG_RUNTIME_DIR/tessera-debug.XXXXXXXX")
TESSERA_BACKEND=nested \
XDG_DATA_HOME="$runtime/data" XDG_CONFIG_HOME="$runtime/config" \
XDG_STATE_HOME="$runtime/state" TESSERA_IPC_SOCKET="$runtime/tessera.sock" \
  rust-gdb --args target/debug/tessera
```

`rust-lldb target/debug/tessera` is the equivalent. To debug a companion
instead, attach to it as in [§4](#idle-and-lock).

- `dev` keeps line tables, which is enough to step while holding rebuild cost
  down. Set `RUST_BACKTRACE=1` for a captured backtrace.
- `release-fast` keeps symbol names and line tables but not local variables:
  attach to it for a backtrace or a `perf` sample, not to step.
- A compositor panic takes the session down, so treat any panic as a bug, never
  as a recoverable state ([Error Handling & Panic Discipline](error-handling.md)).

### Open surfaces without keystrokes

The host compositor keeps global `Super` shortcuts, so they never reach a
nested Tessera window. Open a surface at startup instead:

```bash
TESSERA_PREVIEW=control-center \
XDG_DATA_HOME=/tmp/tessera-dev/data \
  cargo run --locked --profile release-fast -p tessera
```

`TESSERA_PREVIEW` accepts `control-center` (or `control_center`), `skylight`,
`vista`, `pivot`, and `reel`. For repeated overlay work, add a non-`Super` binding to the
development `config.toml`:

```toml
[[keybind]]
mods = ["ctrl", "alt"]
key = "s"
action = "control_center"
```

Headless asset dumps use the same surface code without a running compositor:

```bash
TESSERA_AVATAR_DEBUG_DUMP=/tmp/tessera-avatar.png \
TESSERA_AVATAR_DEBUG_TIME=1.0 \
  cargo run -p tessera-shell --features persona --example debug_avatar
```

---

## 6. Hot Reload

| Artifact | Behavior |
| :--- | :--- |
| `$XDG_CONFIG_HOME/tessera/config.toml` | Re-read while the session runs, including `[ipc.scope_executables]` and `[wallpaper]`. A valid edit applies without a restart; an invalid one keeps the previous configuration and logs a diagnostic |
| Wallpaper environment overrides (`TESSERA_WALLPAPER_MODEL`) | Read at process start only |
| Theme vector assets and icons | Decoded once into premultiplied BGRA at startup (ADR-0233) |
| Avatar image, `avatar.vrm`, motion library | Watched recursively; rebuilt off-thread and published only when decoding, motion discovery, and GPU upload all succeed (ADR-0097). Logs `avatar hot reloaded` |
| Rust source | **Not** hot-reloaded: the code lives in the running executable |

The configuration reload contract is normative in the
[Configuration Reference](../reference/config.md).

A Rust change needs a restart:

1. Save the edit.
2. `cargo check --locked -p <crate>`, or wait for the editor's check.
3. Stop the session: `Ctrl+C`, or `tessera quit` on a DRM session.
4. Start it again with the same command.
5. Relaunch whatever inner client the test needs.

Every run recreates windows, Wayland connections, IPC state, and grants, so
script the launch line rather than retyping it.

---

## 7. Shader Rebuilds

Editing a `.slang` source under `tessera-material` or `tessera-scene` needs no
separate generation step: `build.rs` invokes `slangc` and `spirv-val` directly
into `OUT_DIR` on every build that sees a source change, and the C sources
embed the resulting `.spv` files via C23 `#embed` against Optics' published
`<optics/gfx/shader_abi.h>` contract (Optics ADR-0210). The build machine needs
`slangc` and `spirv-val`; there is no committed `.spv` artifact to forget.

---

## 8. See Also

- [Setup](setup.md) — toolchain, Optics installation, worktree choice
- [Nested Backend Development](nested-backend.md) — runtime model and validation targets
- [Development Environment Variables](environment-variables.md) — every override on this page
- [Previews](verification/previews.md) — the lock and Settings previews in full
- [Manual Verification Playbook](verification/manual-verification.md) — checks a machine cannot decide
- [Testing Standards](standards/testing.md) — runner rules and test layout
- [Build and Run](../how-to/build-and-run.md) — the user-facing build and start path
