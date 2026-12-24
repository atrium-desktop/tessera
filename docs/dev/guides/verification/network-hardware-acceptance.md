[Verification Index](index.md) > [Manual Verification Playbook](manual-verification.md) > Network and Casting Hardware Acceptance

---

# Network and Casting Hardware Acceptance

This is the Layer 4 acceptance gate for the station-network service
(`tessera-networkd`,
[ADR-0242](../../../adr/0242-networkmanager-owns-station-networking-behind-a-neutral-service.md))
and the Miracast caster. It complements the automated fake-daemon suites:
those prove protocol and policy, this gate proves the host's real
Kestrel/NetworkManager and radio. Sink quirks and diagnostics live in the
[Miracast Operational Runbook](../runbooks/miracast.md).

## 1. Automated live checks

These are [live tests](../../standards/testing.md#5-live-tests): `#[ignore]`d
because they require a live service. They never connect, disconnect, or form a
P2P group.

```bash
cargo build --locked -p tessera-network-system --bins
cargo nextest run -p tessera-network-system --run-ignored only \
  -E 'test(live_)' --no-capture

# Optional Miracast P2P live checks (ADR-0338; requires VA-API/FFmpeg dev headers):
cargo build --locked -p tessera-cast --bins
cargo nextest run -p tessera-tests --features miracast --run-ignored only \
  -E 'test(live_)' --no-capture
./target/debug/tessera-cast probe
```

`tessera-network-system`'s live test opens the real NetworkManager backend,
subscribes over the service socket, asserts an available snapshot with a
Wi-Fi radio, and sends a real `ScanWifi`. The `tessera-tests` live test opens
the selected P2P authority and runs `StartFind`/`Peers`/`StopFind`.

The real-hardware test caught a `Settings.ListConnections` object-path bug that
the fake API had masked; keep this gate in the release checklist.

## 2. Station operations (isolated test AP required)

Do not run these on a host whose only uplink is the interface under test.
Use a disposable access point and a wired/out-of-band console.

```bash
# Creates and deletes a non-autoconnecting profile named tessera-live-test.
# Skips when polkit cannot authorize the create; run it in a desktop session.
cargo nextest run -p tessera-network-system --run-ignored only \
  -E 'test(live_networkmanager_profile)' --no-capture
```

- [ ] Auto selects Kestrel first and uses NetworkManager when Kestrel is
      absent. Explicit selection of a stopped service reports unavailable
      and leaves it stopped.
- [ ] Scan lists access points with correct security and signal bars.
- [ ] Connect to WPA2-PSK, WPA3-SAE, and open networks; disconnect; reconnect.
- [ ] Forget a saved network; verify the profile is gone from `nmcli`.
- [ ] Toggle auto-connect on a saved network; verify `connection.autoconnect`.
- [ ] Toggle the radio off/on; verify Wi-Fi disabled and restored.
- [ ] As an unprivileged user whose polkit policy denies settings changes,
      verify a named refusal is surfaced, not a retry loop or a fabricated
      success.
- [ ] On a wired-primary host, verify `NetworkState::Wired` and the physical
      interface name.
- [ ] Repeat on a Kestrel host with `backend = "kestrel"` and `backend = "auto"`.
- [ ] Unplug/replug a USB Wi-Fi adapter; verify the service adopts the new
      device path without a session restart.

## 3. Casting group formation (real sink)

- [ ] On a Kestrel host, use `probe` and `discover`, form a
      group with the reference TV, complete RTSP M1–M6/SETUP/PLAY, and tear
      down cleanly.
- [ ] On NetworkManager + wpa_supplicant: `probe` reports `wifi-p2p device
      ready`, `discover` lists the TV, `cast` forms the volatile profile and
      streams.
- [ ] During an active group, send `SIGINT` and `SIGTERM` to the CLI and to
      `tessera-castd`; verify `DeactivateConnection` and no residual
      `"Tessera cast"` profile/group.
- [ ] Record the TV model, firmware, and host state with the result; record
      any new sink quirk in the
      [Miracast Operational Runbook](../runbooks/miracast.md).

## 4. Release rule

A release that changes `tessera-network*`, the cast radio, or the WPA/WFD
mapping is not production-ready until sections 1 and 2 pass on the target
distribution, and section 3 passes when Miracast is advertised. Record the
date, host, distribution, Kestrel/NetworkManager versions, and TV model in the
[Support Matrix](support-matrix.md).
