# tessera

`tessera` is the executable composition root for autonomous surface shell, a
Wayland compositor built on gfx and optics-ui.

## Responsibilities

- Initialize logging, configuration, the presentation backend, and the
  graphics stack.
- Select compositor mode or a native domain command before initializing the
  corresponding runtime.
- Construct the Wayland server, renderer, shell components, wallpaper, and
  IPC server.
- Run the frame loop and route input, window actions, application launches,
  configuration reloads, and IPC commands between the library crates.

## Boundaries

Reusable models and mechanisms do not belong in this crate. They live in the
corresponding `tessera-*` library so the executable remains wiring and lifecycle
code. The executable selects the presentation backend from `TESSERA_BACKEND`:
`auto` nests inside an existing session and drives DRM/KMS on a bare TTY, and
`headless` presents to an offscreen virtual output (`VIRTUAL-headless`) for
automated E2E verification.

## Shell Process

Ordinary desktop chrome (the Dock, Pivot, the Control Center, notification
toasts, system readings and the battery barrier) runs in the supervised
`tessera-shell` process, which this executable starts beside itself
([ADR-0297](../../docs/adr/0297-shell-client-panel-role-and-supervision.md)).
Product builds select chrome components with the features of
`tessera-shell-client`; the compositor keeps the trusted and scene-dependent
chrome and has no chrome features of its own.

## Runtime Effect

Running `tessera` composites client surfaces and shell chrome into a nested
window or directly onto a KMS display, exposes a Wayland display to clients,
and serves the control socket at `$XDG_RUNTIME_DIR/tessera.sock`. Interaction Domain
application launch additionally requires the packaged systemd user service
with delegated `cpu`, `memory`, and `pids` controllers; other compositor
functions remain available when that preflight fails.

Running `tessera` with a resource subcommand instead connects to an existing
session without entering the compositor runtime. For example:

```bash
tessera display
tessera window
tessera workspace switch next
```

## Use

For cross-repository development, create a linked Tessera worktree next to the
Optics checkout, enable the local Cargo patch there, then build and run:

```bash
git worktree add -b local ../tessera-local main
cd ../tessera-local
cp .cargo/optics-local.toml .cargo/config.toml
git config core.hooksPath .githooks
meson compile -C ../optics/build
cargo check -p tessera
cargo run -p tessera
```

The repository [Quick Start](../../README.md#quick-start) contains the full
dependency build sequence. Contributors editing both repositories should
follow
[Local Worktree](../../docs/dev/guides/local-worktree.md).

## Related Documentation

- [Architecture](../../docs/explanation/architecture.md)
- [Setup](../../docs/dev/guides/setup.md)
- [Workspace layout](../../docs/dev/project-layout.md)

## Bluetooth service

Bluetooth runs out of process in `tessera-bluetoothd` (`tessera-bluetooth-system`),
supervised by `crates/tessera/src/bluetooth.rs` over `$XDG_RUNTIME_DIR/tessera-bluetoothd.sock`
([ADR-0339](../../docs/adr/0339-out-of-process-bluetooth-service.md)). The
compositor never links `tessera-dbus` or BlueZ; a session without a live
service or adapter reports Bluetooth as unavailable.

Implement `tessera_bluetooth::BluetoothBackend` for another provider and wire
its selection in `crates/tessera-bluetooth-system/src/selection.rs`. Keep
provider-specific identifiers and calls inside `tessera-bluetooth-system`.
Preview sessions launch `tessera-bluetoothd --backend mock`.

Run `cargo test -p tessera-bluetooth-system --lib live_bluez_discovery -- --ignored --nocapture`
on a powered, idle adapter to exercise a 20-second BlueZ discovery session.
This test leaves pairing and connection settings alone.

### Bluetooth regression checks

Run `cargo run --locked -p xtask -- check-boundaries` to verify that `tessera`
never links `tessera-dbus` or `tessera-bluetooth-system`.

Run `cargo test --locked -p tessera-bluetooth -p tessera-bluetooth-system` and
`cargo test --locked -p tessera -p tessera-desktop -p tessera-protocol -p tessera-shell --lib bluetooth`
with `dbus-daemon` installed. These tests use a private bus, a real Unix-socket
daemon round-trip, and mock devices. The live scan above is opt-in.

| Boundary | Regression coverage |
| --- | --- |
| BlueZ method signatures, reported paths, adapter selection and rejected commands | `crates/tessera-bluetooth-system/src/bluez/tests.rs` |
| Shared discovery, repeated scans and refused stop | Private bus with a simulated second client |
| Daemon round-trip, socket hygiene, bounded stop and on-demand reopen | `crates/tessera-bluetooth-system/src/daemon.rs` |
| Compositor client snapshot/notice handling and disconnected command discard | `crates/tessera/src/bluetooth.rs` |
| Power notice after confirmation | `runtime/system.rs` and daemon tests |
| Device address validation and older status payloads | Desktop and protocol tests |
| Scan on entry and device row actions | Control Center tests |

For manual acceptance use a spare peripheral in a regular session. Compare
`tessera system status --json` with the panel before and after each action.
Verify the power switch, scanning, pairing, reconnecting, disconnecting and
forgetting the spare device. Check PIN confirmation with a registered BlueZ
agent. Confirm that an unavailable adapter shows no devices or power switch.
