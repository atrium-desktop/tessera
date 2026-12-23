# tessera-bluetooth

Backend-neutral Bluetooth snapshot, backend trait, deterministic mock, and the
per-user Unix-socket protocol shared between the compositor and
`tessera-bluetoothd` (ADR-0339).

This crate has no D-Bus dependency and no socket server. The system D-Bus BlueZ
provider and `tessera-bluetoothd` binary live in `tessera-bluetooth-system`;
the compositor links only this crate and never links `tessera-dbus`.
