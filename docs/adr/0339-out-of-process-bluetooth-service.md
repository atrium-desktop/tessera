---
id: ADR-0339
title: "Out-of-process Bluetooth service (`tessera-bluetoothd`)"
status: accepted
date: 2026-12-23
scope: [bluetooth, runtime, dbus, architecture, packaging]
superseded_by: null
negative_knowledge: true
---

# 0339. Out-of-process Bluetooth service (`tessera-bluetoothd`)

- Status: Accepted
- Date: 2026-12-23
- Deciders: Tessera Maintainers
- Amends: [ADR-0175](0175-bluetooth-peripheral-subsystem-and-bluez-bridge.md), [ADR-0207](0207-compositor-dbus-isolation-and-prebaked-cursor-strategy.md)
- Related: [ADR-0242](0242-networkmanager-owns-station-networking-behind-a-neutral-service.md), [ADR-0281](0281-session-loss-and-service-stop-are-bounded.md), [ADR-0159](0159-package-boundaries-follow-capabilities.md)

---

## Context and Problem Statement

[ADR-0207](0207-compositor-dbus-isolation-and-prebaked-cursor-strategy.md)
established that system D-Bus connections must live in companion processes
rather than inside the Wayland compositor. After
[ADR-0242](0242-networkmanager-owns-station-networking-behind-a-neutral-service.md)
moved NetworkManager and Kestrel into `tessera-networkd` and
[ADR-0271](0271-content-type-hints-connector-content-type-and-screensaver-inhibit-bridge.md)
placed `org.freedesktop.ScreenSaver` in `tessera-idle`, Bluetooth remained the
only system D-Bus edge still linked into `crates/tessera`:

1. **Unclosed crash and restart boundary**: BlueZ calls ran on an in-process
   worker thread inside `tessera`. A stuck D-Bus call, protocol edge case, or
   future interactive `org.bluez.Agent1` pairing handler could not be restarted
   independently without tearing down the entire Wayland session.
2. **Feature-flag complexity without architectural necessity**: `crates/tessera`
   carried `bluetooth-bluez` and `dbus-system` features solely to allow building
   the compositor without `tessera-dbus`, while `xtask check-boundaries` had to
   maintain special-case feature checks for an optional D-Bus edge.
3. **Preparation for interactive pairing (`org.bluez.Agent1`)**: PIN, passkey,
   and confirmation pairing requires exporting a D-Bus object on the system bus
   and handling unsolicited inbound callbacks. Owning that server lifecycle in a
   dedicated per-user service keeps the compositor purely a Unix-socket client.

## Decision Drivers

- **Zero system D-Bus in the compositor**: `crates/tessera` must never link
  `tessera-dbus` or `tessera-bluetooth-system` in any build configuration.
- **Exact structural parity with `tessera-networkd` (ADR-0242)**: Reuse the
  proven two-crate split, framed JSON Unix-socket protocol, owner-only socket
  directory checks, sibling supervision, and bounded shutdown (ADR-0281).
- **KISS and clean break**: Retire `bluetooth-bluez` and `dbus-system` features
  from `crates/tessera` rather than carrying compatibility shims for an
  in-process backend that no longer exists.
- **Honest absence and deterministic testing**: Production modes (`auto`,
  `bluez`) never fall back to `MockBluetoothBackend` (`[INV-BT-HONEST-ABSENCE]`),
  and BlueZ D-Bus encoding remains directly verified against a private D-Bus
  daemon in CI.

## Decision Outcome

### 1. Two-Crate Package Pair

- **`crates/tessera-bluetooth`** (pure contract crate): defines `BackendKind`,
  `BluetoothSnapshot`, `BluetoothNotice`, `BluetoothBackend`,
  `UnavailableBluetoothBackend`, `MockBluetoothBackend`, and the versioned
  length-prefixed JSON Unix-socket protocol (`Request`, `Event`,
  `default_socket_path` -> `$XDG_RUNTIME_DIR/tessera-bluetoothd.sock`). It has
  no `tessera-dbus` dependency and no socket server.
- **`crates/tessera-bluetooth-system`** (provider + daemon): owns `BluezBackend`
  (preserving single-adapter stability, per-adapter device isolation,
  ObjectManager-reported device paths, 20-second bounded discovery with
  refused-stop retry, and 3-strike refresh loss invalidation), backend selection
  (`auto | bluez | mock`), and the `tessera-bluetoothd` binary.

### 2. Supervision, Socket Hygiene, and Bounded Shutdown

- `crates/tessera/src/bluetooth.rs` supervises the sibling `tessera-bluetoothd`
  binary via `trusted_sibling_program("tessera-bluetoothd")`, validates that
  the socket's parent directory is owner-only (`mode & 0o022 == 0`), discards
  commands queued while disconnected, and consumes `Event::Status`,
  `Event::Notice`, and `Event::Error` on a background thread.
- `tessera-bluetoothd` installs `PR_SET_PDEATHSIG = SIGTERM` on Linux, binds
  its socket with mode `0600` (refusing non-sockets and shared directories),
  unlinks the socket before stopping, and joins its worker with a 2-second
  budget (ADR-0281).
- Preview sessions launch `tessera-bluetoothd --backend mock`, which seeds a
  connected fixture device; production sessions launch `--backend auto` and
  reopen an unavailable BlueZ service with 5–60 s exponential backoff plus
  immediate retry on command.

### 3. Hard Boundary Enforcement

- `tessera-dbus`, `bluetooth-bluez`, and `dbus-system` are removed from
  `crates/tessera/Cargo.toml`.
- `xtask check-boundaries` forbids any `tessera -> tessera-dbus` or
  `tessera -> tessera-bluetooth-system` dependency edge.
- `tessera-bluetoothd` is added as a `core` binary in `data/manifest.toml` and
  `scripts/lib/build.py`.

## Rejected Alternatives & Negative Knowledge

### Merging Bluetooth into `tessera-networkd`
- **Why considered**: Avoids adding another small daemon binary.
- **Why rejected**: Station networking (Kestrel/NetworkManager) and Bluetooth
  peripherals (BlueZ + future interactive `Agent1` pairing) have independent
  failure modes, polling cadences, and lifecycles. Combining them would allow a
  stalled Bluetooth call or pairing exchange to disrupt Wi-Fi state and
  reconnection.

### Keeping `dbus-system` / `bluetooth-bluez` as no-op features on `crates/tessera`
- **Why considered**: Preserves old `cargo check --features dbus-system`
  invocations.
- **Why rejected**: No-op compatibility features mislead readers into thinking
  the compositor still conditionally compiles D-Bus code. Breaking clean makes
  the zero-D-Bus guarantee obvious in the manifest and enforceable in CI.

## Consequences

### Positive
- Completes [ADR-0207](0207-compositor-dbus-isolation-and-prebaked-cursor-strategy.md):
  the `tessera` compositor binary has zero `tessera-dbus` dependencies.
- `tessera-bluetoothd` can be restarted, debugged, and hardware-tested
  independently without restarting the Wayland session.
- Provides a clean, isolated home for future `org.bluez.Agent1` PIN/passkey
  confirmation handling.

### Negative / Trade-offs
- Adds one additional `core` sibling binary (`tessera-bluetoothd`) to build,
  install, and upgrade alongside `tessera`.
