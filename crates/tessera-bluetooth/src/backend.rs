//! Daemon-neutral Bluetooth backend contract and snapshot types (ADR-0175, ADR-0339).

use serde::{Deserialize, Serialize};
use tessera_desktop::system::{BluetoothDevice, BluetoothLinkState};

/// Which provider backs the current [`BluetoothSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Bluez,
    Mock,
    #[default]
    Unavailable,
}

impl BackendKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bluez => "bluez",
            Self::Mock => "mock",
            Self::Unavailable => "unavailable",
        }
    }
}

/// One-shot user-facing notification emitted when a Bluetooth command completes
/// or fails, so chrome never fabricates optimistic success (ADR-0175).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BluetoothNotice {
    Power { enabled: bool },
    Failed,
}

/// Snapshot of the Bluetooth state published by `tessera-bluetoothd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothSnapshot {
    /// Whether a Bluetooth service and adapter answered.
    #[serde(default)]
    pub available: bool,
    /// Which provider produced this snapshot.
    #[serde(default)]
    pub backend: BackendKind,
    /// Adapter power from the service, or `None` when no service answered.
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub state: BluetoothLinkState,
    #[serde(default)]
    pub devices: Vec<BluetoothDevice>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl Default for BluetoothSnapshot {
    fn default() -> Self {
        Self {
            available: false,
            backend: BackendKind::Unavailable,
            enabled: None,
            state: BluetoothLinkState::Unavailable,
            devices: Vec::new(),
            last_error: None,
        }
    }
}

impl BluetoothSnapshot {
    /// Honest unavailable reading with a named reason.
    pub fn unavailable(backend: BackendKind, reason: impl Into<String>) -> Self {
        Self {
            available: false,
            backend,
            enabled: None,
            state: BluetoothLinkState::Unavailable,
            devices: Vec::new(),
            last_error: Some(reason.into()),
        }
    }

    /// Read a snapshot directly from any [`BluetoothBackend`].
    pub fn from_backend(backend: &dyn BluetoothBackend) -> Self {
        let enabled = backend.enabled();
        let state = backend.state();
        let available = enabled.is_some() && state != BluetoothLinkState::Unavailable;
        Self {
            available,
            backend: backend.kind(),
            enabled,
            state,
            devices: backend.devices(),
            last_error: None,
        }
    }

    /// The peripheral the HUD names, if the adapter holds a live link.
    pub fn connected_device(&self) -> Option<&BluetoothDevice> {
        self.devices.iter().find(|device| device.connected)
    }
}

/// Daemon-neutral backend contract for managing Bluetooth peripherals.
pub trait BluetoothBackend: Send + Sync {
    /// Which provider implements this backend.
    fn kind(&self) -> BackendKind;
    /// Power the adapter on or off.
    fn set_enabled(&self, enabled: bool) -> Result<(), String>;
    /// Start an active discovery scan. Discovery auto-stops after a bounded
    /// window; a second call extends the window rather than restarting it.
    fn scan(&self) -> Result<(), String>;
    /// Pair with a discovered peripheral.
    fn pair(&self, address: &str) -> Result<(), String>;
    /// Connect to a known peripheral.
    fn connect(&self, address: &str) -> Result<(), String>;
    /// Tear down the link to a peripheral.
    fn disconnect(&self, address: &str) -> Result<(), String>;
    /// Remove host-side pairing keys for a peripheral.
    fn forget(&self, address: &str) -> Result<(), String>;
    /// Periodic refresh from the service worker thread.
    ///
    /// Discovery results and link state move on their own, so the worker
    /// polls rather than only reacting to commands. Implementations bound
    /// the work internally (interval or discovery-window gate) so this can
    /// be called on every worker wakeup.
    fn poll(&self);
    /// `Some(false)` is a powered-off adapter; `None` means no Bluetooth
    /// service answered at all.
    fn enabled(&self) -> Option<bool>;
    /// Current adapter/link state.
    fn state(&self) -> BluetoothLinkState;
    /// Known and discovered peripherals, ordered for presentation: connected
    /// first, then paired, then in-range only.
    fn devices(&self) -> Vec<BluetoothDevice>;

    /// Complete snapshot of this backend's current state.
    fn snapshot(&self) -> BluetoothSnapshot {
        let enabled = self.enabled();
        let state = self.state();
        let available = enabled.is_some() && state != BluetoothLinkState::Unavailable;
        BluetoothSnapshot {
            available,
            backend: self.kind(),
            enabled,
            state,
            devices: self.devices(),
            last_error: None,
        }
    }
}

/// Backend for a host with no Bluetooth service: honest and inert.
///
/// It never fabricates a radio state (`enabled()` is `None`) and refuses
/// every mutation, so chrome presents the adapter as unavailable instead of
/// pretending (`[INV-BT-HONEST-ABSENCE]`).
#[derive(Debug, Clone)]
pub struct UnavailableBluetoothBackend {
    reason: String,
}

impl Default for UnavailableBluetoothBackend {
    fn default() -> Self {
        Self::new("no bluetooth service available")
    }
}

impl UnavailableBluetoothBackend {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl BluetoothBackend for UnavailableBluetoothBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Unavailable
    }
    fn set_enabled(&self, _enabled: bool) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn scan(&self) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn pair(&self, _address: &str) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn connect(&self, _address: &str) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn disconnect(&self, _address: &str) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn forget(&self, _address: &str) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn poll(&self) {}
    fn enabled(&self) -> Option<bool> {
        None
    }
    fn state(&self) -> BluetoothLinkState {
        BluetoothLinkState::Unavailable
    }
    fn devices(&self) -> Vec<BluetoothDevice> {
        Vec::new()
    }
    fn snapshot(&self) -> BluetoothSnapshot {
        BluetoothSnapshot::unavailable(BackendKind::Unavailable, self.reason.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_backend_is_honest_and_inert() {
        let backend = UnavailableBluetoothBackend::default();
        assert_eq!(backend.kind(), BackendKind::Unavailable);
        assert_eq!(backend.enabled(), None);
        assert_eq!(backend.state(), BluetoothLinkState::Unavailable);
        assert!(backend.devices().is_empty());
        assert!(!backend.snapshot().available);
        for result in [
            backend.set_enabled(true),
            backend.scan(),
            backend.pair("AC:12:34:56:78:9A"),
            backend.connect("AC:12:34:56:78:9A"),
            backend.disconnect("AC:12:34:56:78:9A"),
            backend.forget("AC:12:34:56:78:9A"),
        ] {
            assert!(result.is_err(), "an absent service must refuse mutation");
        }
    }
}
