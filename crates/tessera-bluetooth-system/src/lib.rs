//! System Bluetooth service backend and the `tessera-bluetoothd` process
//! (ADR-0175, ADR-0207, ADR-0339).
//!
//! This package owns the system D-Bus connection for Bluetooth (`org.bluez`).
//! The compositor never links it: it supervises `tessera-bluetoothd` and speaks
//! the neutral Unix-socket protocol in `tessera-bluetooth`.

pub mod bluez;
pub mod daemon;
pub mod selection;

pub use bluez::BluezBackend;
pub use selection::DaemonBackend;
