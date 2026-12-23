//! Backend-neutral Bluetooth contract and service protocol (ADR-0339).
//!
//! This crate defines the snapshot shape, the synchronous [`BluetoothBackend`]
//! contract, the deterministic [`MockBluetoothBackend`], and the framed Unix
//! socket protocol shared by the compositor and `tessera-bluetoothd`.
//!
//! It deliberately contains no D-Bus client, no BlueZ types, and no socket
//! server. Those live in `tessera-bluetooth-system` (`tessera-bluetoothd`), so
//! the compositor never links `tessera-dbus` (ADR-0207, ADR-0339).

pub mod backend;
pub mod mock;
pub mod protocol;

pub use backend::{
    BackendKind, BluetoothBackend, BluetoothNotice, BluetoothSnapshot, UnavailableBluetoothBackend,
};
pub use mock::{MockBluetoothBackend, MockState};
