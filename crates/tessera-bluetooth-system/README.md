# tessera-bluetooth-system

System D-Bus BlueZ backend, backend selection, and the `tessera-bluetoothd`
out-of-process service (ADR-0339).

The compositor never links this crate or `tessera-dbus`. It supervises
`tessera-bluetoothd` as a sibling executable and speaks the framed Unix-socket
protocol in `tessera-bluetooth` over `$XDG_RUNTIME_DIR/tessera-bluetoothd.sock`.
