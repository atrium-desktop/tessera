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
| `./scripts/run-nested-dev.sh` | Isolated config, data, IPC | No (windowed) | Fast UI, layout, and shell iteration |
| `./scripts/run-drm-dev.sh` | Isolated config, data, IPC, D-Bus | DRM on spare VT | Bare-metal KMS/rendering checks without touching your main desktop |
| [User systemd drop-in](#against-the-live-systemd-session-user-drop-in) | None (live host session) | Yes (full `tessera.service` grants) | Real-world pacing, scheduling, compile-load, and portal/D-Bus testing without modifying `/usr` |

### With the development wrappers

Use the wrappers by default. They build the compositor and every companion
binary in one profile, isolate the session's state from your host session, and
drop `--locked` automatically when the local Optics patch is installed:

```bash
./scripts/run-nested-dev.sh                 # windowed, inside the current desktop
./scripts/run-nested-dev.sh --build-only    # compile only
./scripts/run-nested-dev.sh --no-build      # run the existing binaries
./scripts/run-nested-dev.sh --profile debug # dev-profile build, for a debugger
./scripts/run-drm-dev.sh                    # on a spare VT: direct DRM/KMS
```

`run-nested-dev.sh` exports:

| Setting | Value |
| :--- | :--- |
| `TESSERA_BACKEND` | `nested` |
| `TESSERA_IPC_SOCKET` | `/tmp/tessera-dev/tessera.sock` |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` | `/tmp/tessera-dev/{config,data,state}` |
| `TESSERA_PREVIEW` | `control-center`, unless already set; `TESSERA_PREVIEW=` disables it |
| Cargo profile | `release-fast` |

Each default is overridable through `TESSERA_DEV_PROFILE`,
`TESSERA_DEV_CONFIG_HOME`, `TESSERA_DEV_DATA_HOME`, `TESSERA_DEV_STATE_HOME`,
and `TESSERA_DEV_IPC_SOCKET`. The script also authorizes the workspace-built
`tessera-settings` in the isolated config's `[ipc.scope_executables]`, so
Settings opens writable.

`run-drm-dev.sh` derives one instance per VT (`tty3`, `tty4`, …). Each instance
gets its own config, data, and state directories, its own IPC socket directory
under `$XDG_RUNTIME_DIR/tessera-dev-<instance>/`, and a private D-Bus session,
so several VTs can run isolated sessions at once. Name an instance with
`--instance <name>` or `TESSERA_DEV_INSTANCE`; keep the host bus with
`TESSERA_DEV_DBUS_RUN_SESSION=0`.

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
and the system-granted `LimitRTPRIO` / `LimitNICE` / `LimitMEMLOCK` limits of
`tessera.service` without installing to `/usr` — override `ExecStart` with a
user-level systemd drop-in.

#### Enable the override

1. Build the release compositor and confirm the binary runs cleanly before
   logging out:

   ```bash
   cargo build --release --locked -p tessera
   ./target/release/tessera --help
   ```

   Use the absolute path to your checkout in `ExecStart` below (systemd
   requires absolute paths).

2. Create a user-level drop-in for `tessera.service` (no `sudo` required). The
   leading empty `ExecStart=` clears the vendor unit's command before setting
   the workspace binary:

   ```bash
   mkdir -p ~/.config/systemd/user/tessera.service.d
   cat <<'EOF' > ~/.config/systemd/user/tessera.service.d/dev-override.conf
   [Service]
   ExecStart=
   ExecStart=/path/to/tessera/target/release/tessera
   EOF
   ```

3. Reload the user manager and verify that the override took effect:

   ```bash
   systemctl --user daemon-reload
   systemctl --user show -p ExecStart -p NeedDaemonReload tessera.service
   ```

   Confirm `NeedDaemonReload=no` and that `ExecStart` points to your workspace
   binary.

4. Log out of the current graphical session and sign back in through your
   greeter (`greetd` / TTY login). Do **not** run `systemctl --user restart
   tessera.service` from inside the active desktop — restarting the compositor
   closes every open window. After login, verify the running executable:

   ```bash
   readlink -f "/proc/$(pgrep -x tessera)/exe"
   ```

   Subsequent rebuilds (`cargo build --release --locked -p tessera`) take effect
   on the next login without editing the drop-in again.

#### Disable and roll back

Remove the drop-in and reload the user manager to return to `/usr/bin/tessera`:

```bash
rm -f ~/.config/systemd/user/tessera.service.d/dev-override.conf
systemctl --user daemon-reload
```

If an experimental build fails to start from a greeter (`tty1`), switch to a
spare VT (`Ctrl+Alt+F2`), log in, run the two rollback commands above, and
switch back (`Ctrl+Alt+F1`) to sign in with the system binary.

---

## 2. Verify a Change

1. Pick a session from the table above. For a quick check of desktop and client
   behavior, run `./scripts/run-nested-dev.sh` from the repository root and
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
| Run the compositor for pacing or chrome work | `./scripts/run-nested-dev.sh` |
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
| `tessera-idle` | `tessera-idle` | `cargo build --locked --profile release-fast -p tessera-idle` |
| `tessera-lock` | `tessera-lock` | `cargo build --locked --profile release-fast -p tessera-lock` |
| `tessera-networkd` | `tessera-network-system` | `cargo build --locked --profile release-fast -p tessera-network-system` |
| `tessera-castd` | `tessera-cast` | `cargo build --locked --profile release-fast -p tessera-cast` |
| `tessera-settings` | `tessera-settings` | `cargo build --locked --profile release-fast -p tessera-settings` |

`tessera-cast` builds both the `tessera-cast` diagnostic CLI and
`tessera-castd`; choose one with `--bin`. The whole set at once:

```bash
cargo build --locked --profile release-fast \
  -p tessera -p tessera-idle -p tessera-lock \
  -p tessera-network-system -p tessera-cast -p tessera-settings
```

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
./scripts/run-nested-dev.sh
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
or `target/release-fast/tessera-idle --lock-now`), then attach the same way:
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
# without touching NetworkManager or iwd.
cargo run --locked -p tessera-network-system --bin tessera-networkd -- \
  --backend mock --socket "$XDG_RUNTIME_DIR/tessera-dev/sockets/tessera-networkd.sock"

# Test pattern instead of a ScreenCast portal capture.
cargo run --locked -p tessera-cast --bin tessera-castd -- \
  --source pattern --socket "$XDG_RUNTIME_DIR/tessera-dev/sockets/tessera-castd.sock"
```

### Settings

Settings needs a compositor and the IPC scope. Against a wrapper session:

```bash
TESSERA_IPC_SOCKET=/tmp/tessera-dev/tessera.sock \
  cargo run --locked --profile release-fast -p tessera-settings -- display
```

A build from a different profile opens read-only unless its path is in
`[ipc.scope_executables]`. The wrapper writes the standard development paths
into the isolated config.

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
RUST_LOG="info,tessera_backend=debug" \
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

Build the `dev` profile once, then start the compositor under the debugger with
the environment the wrapper would export:

```bash
./scripts/run-nested-dev.sh --profile debug --build-only
TESSERA_BACKEND=nested \
XDG_DATA_HOME=/tmp/tessera-dev/data \
XDG_CONFIG_HOME=/tmp/tessera-dev/config \
TESSERA_IPC_SOCKET=/tmp/tessera-dev/tessera.sock \
  rust-gdb --args target/debug/tessera
```

`rust-lldb target/debug/tessera` is the equivalent. To debug a companion
instead, attach to it as in [§3](#idle-and-lock).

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

`TESSERA_PREVIEW` accepts `control-center`, `overview`, `pivot`, and
`switcher`. For repeated overlay work, add a non-`Super` binding to the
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
separate generation step: `build.rs` calls `optics_build::compile_shader`, which
runs `optics-sc` into `OUT_DIR` on every build that sees the source change. The
build machine needs `optics-sc` (from the installed `optics` package or the
sibling checkout), `slangc`, and `spirv-val`; the local worktree discovers the
sibling contract through `OPTICS_BUILD_DIR`, and an installed tree through
`pkg-config optics-gfx-shaders`. There is no committed `.spv`/`.shader.h` pair
to forget ([ADR-0282](../adr/0282-optics-shader-modules-own-pipelines-and-push-blocks.md)).

---

## 8. See Also

- [Setup](setup.md) — toolchain, Optics installation, worktree choice
- [Nested Backend Development](nested-backend.md) — runtime model and validation targets
- [Development Environment Variables](environment-variables.md) — every override on this page
- [Previews](verification/previews.md) — the lock and Settings previews in full
- [Manual Verification Playbook](verification/manual-verification.md) — checks a machine cannot decide
- [Testing Standards](standards/testing.md) — runner rules and test layout
- [Build and Run](../how-to/build-and-run.md) — the user-facing build and start path
