//! Backend selection for `tessera-bluetoothd` (ADR-0339).
//!
//! Production modes (`auto` and `bluez`) open BlueZ over the system D-Bus and
//! never fall back to `MockBluetoothBackend` (`[INV-BT-HONEST-ABSENCE]`).
//! `mock` is reachable only through the explicit `--backend mock` preview/test
//! entry point.

use std::fmt;
use std::str::FromStr;

use tessera_bluetooth::{BluetoothBackend, MockBluetoothBackend, UnavailableBluetoothBackend};

use crate::bluez::BluezBackend;

/// The `--backend` flag accepted by `tessera-bluetoothd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DaemonBackend {
    #[default]
    Auto,
    Bluez,
    Mock,
}

impl DaemonBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bluez => "bluez",
            Self::Mock => "mock",
        }
    }
}

impl fmt::Display for DaemonBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DaemonBackend {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "bluez" => Ok(Self::Bluez),
            "mock" => Ok(Self::Mock),
            other => Err(format!(
                "unknown bluetooth backend '{other}' (expected auto, bluez, or mock)"
            )),
        }
    }
}

/// Open the requested backend. Returns an honest [`UnavailableBluetoothBackend`]
/// when BlueZ or an adapter is absent, never fabricating mock devices.
pub fn open_backend(choice: DaemonBackend) -> Box<dyn BluetoothBackend> {
    select_backend(choice, || Ok(Box::new(BluezBackend::open()?)))
}

fn select_backend(
    choice: DaemonBackend,
    bluez: impl FnOnce() -> Result<Box<dyn BluetoothBackend>, String>,
) -> Box<dyn BluetoothBackend> {
    match choice {
        DaemonBackend::Mock => {
            // Seed a live link so preview shows the HUD's connected-device name
            // and the detail view's "connected" row without host hardware.
            let backend = MockBluetoothBackend::new();
            let _ = backend.connect("AC:12:34:56:78:9A");
            Box::new(backend)
        }
        DaemonBackend::Auto | DaemonBackend::Bluez => match bluez() {
            Ok(backend) => backend,
            Err(error) => Box::new(UnavailableBluetoothBackend::new(format!("BlueZ: {error}"))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_bluetooth::BackendKind;

    #[test]
    fn production_selection_never_falls_back_to_mock() {
        for choice in [DaemonBackend::Auto, DaemonBackend::Bluez] {
            let backend = select_backend(choice, || Err("no adapter".into()));
            assert_eq!(backend.kind(), BackendKind::Unavailable);
            assert!(backend.devices().is_empty());
            assert_eq!(backend.enabled(), None);
        }
    }

    #[test]
    fn mock_selection_seeds_connected_preview_device() {
        let backend = select_backend(DaemonBackend::Mock, || Err("unused".into()));
        assert_eq!(backend.kind(), BackendKind::Mock);
        let snap = backend.snapshot();
        assert!(snap.available);
        assert_eq!(
            snap.connected_device().map(|d| d.name.as_str()),
            Some("Sony WH-1000XM5")
        );
    }

    #[test]
    fn backend_names_round_trip() {
        for choice in [
            DaemonBackend::Auto,
            DaemonBackend::Bluez,
            DaemonBackend::Mock,
        ] {
            assert_eq!(DaemonBackend::from_str(choice.as_str()), Ok(choice));
        }
        assert!(DaemonBackend::from_str("invalid").is_err());
    }
}
