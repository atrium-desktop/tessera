//! Deterministic Bluetooth backend for preview and headless tests.
//!
//! Reachable in the service only through the explicit preview entry point
//! (`--backend mock`); production selection never falls back to it
//! (`[INV-BT-HONEST-ABSENCE]`, ADR-0175, ADR-0339).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tessera_desktop::system::{BluetoothDevice, BluetoothKind, BluetoothLinkState};

use crate::backend::{BackendKind, BluetoothBackend};

/// Controllable mock state. `devices` is the discovered/pairing database and
/// `enabled`/`connected` overlay the live link, mirroring how BlueZ keeps a
/// per-device `Connected` flag separate from the adapter's `Powered`.
#[derive(Debug, Clone)]
pub struct MockState {
    pub enabled: bool,
    pub state: BluetoothLinkState,
    pub devices: Vec<BluetoothDevice>,
    /// True while a discovery scan is "in flight"; the mock clears it on the
    /// next `poll`, so chrome observes a real Scanning → Idle transition.
    pub scanning: bool,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            enabled: true,
            state: BluetoothLinkState::Idle,
            devices: vec![
                BluetoothDevice {
                    address: "AC:12:34:56:78:9A".to_string(),
                    name: "Sony WH-1000XM5".to_string(),
                    kind: BluetoothKind::Audio,
                    connected: false,
                    paired: true,
                    trusted: true,
                },
                BluetoothDevice {
                    address: "10:20:30:40:50:60".to_string(),
                    name: "Keychron K3".to_string(),
                    kind: BluetoothKind::Input,
                    connected: false,
                    paired: true,
                    trusted: true,
                },
                BluetoothDevice {
                    address: "F0:11:22:33:44:55".to_string(),
                    name: "Pixel Buds".to_string(),
                    kind: BluetoothKind::Audio,
                    connected: false,
                    paired: false,
                    trusted: false,
                },
            ],
            scanning: false,
        }
    }
}

/// Headless controllable Bluetooth backend for testing and simulation.
pub struct MockBluetoothBackend {
    state: Arc<Mutex<MockState>>,
    /// Pairing keys BlueZ would hold host-side; `forget` drops them.
    paired: Arc<Mutex<HashMap<String, bool>>>,
}

impl MockBluetoothBackend {
    pub fn new() -> Self {
        Self::with_state(MockState::default())
    }

    pub fn with_state(state: MockState) -> Self {
        let paired = state
            .devices
            .iter()
            .map(|device| (device.address.clone(), device.paired))
            .collect();
        Self {
            state: Arc::new(Mutex::new(state)),
            paired: Arc::new(Mutex::new(paired)),
        }
    }

    pub fn inner(&self) -> Arc<Mutex<MockState>> {
        self.state.clone()
    }

    /// Connect a named seed device in one call, the mock analogue of the
    /// preview seeding the network service performs.
    pub fn connect(&self, address: &str) -> Result<(), String> {
        BluetoothBackend::connect(self, address)
    }
}

impl Default for MockBluetoothBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl BluetoothBackend for MockBluetoothBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Mock
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.enabled = enabled;
        if !enabled {
            st.state = BluetoothLinkState::Disabled;
            st.scanning = false;
            for device in &mut st.devices {
                device.connected = false;
            }
        } else if st.state == BluetoothLinkState::Disabled {
            st.state = BluetoothLinkState::Idle;
        }
        Ok(())
    }

    fn scan(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.enabled {
            return Err("bluetooth adapter is disabled".to_string());
        }
        st.state = BluetoothLinkState::Scanning;
        st.scanning = true;
        Ok(())
    }

    fn pair(&self, address: &str) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.enabled {
            return Err("bluetooth adapter is disabled".to_string());
        }
        let device = st
            .devices
            .iter_mut()
            .find(|device| device.address == address)
            .ok_or_else(|| format!("device '{address}' not found"))?;
        device.paired = true;
        self.paired
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(address.to_string(), true);
        Ok(())
    }

    fn connect(&self, address: &str) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.enabled {
            return Err("bluetooth adapter is disabled".to_string());
        }
        if !st.devices.iter().any(|device| device.address == address) {
            return Err(format!("device '{address}' not found"));
        }
        for device in &mut st.devices {
            device.connected = device.address == address;
        }
        st.state = BluetoothLinkState::Connected;
        Ok(())
    }

    fn disconnect(&self, address: &str) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let was = st.state == BluetoothLinkState::Connected;
        for device in &mut st.devices {
            if device.address == address {
                device.connected = false;
            }
        }
        if was {
            st.state = BluetoothLinkState::Idle;
        }
        Ok(())
    }

    fn forget(&self, address: &str) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut keys = self.paired.lock().unwrap_or_else(|e| e.into_inner());
        keys.remove(address);
        let was_connected = st.state == BluetoothLinkState::Connected;
        if let Some(device) = st.devices.iter_mut().find(|d| d.address == address) {
            device.paired = false;
            device.trusted = false;
            if device.connected {
                device.connected = false;
                if was_connected {
                    st.state = BluetoothLinkState::Idle;
                }
            }
        }
        Ok(())
    }

    fn poll(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // A scan settles on the next poll: the enumerated device list is
        // already present, so discovery only clears the `Scanning` flag.
        if st.scanning {
            st.scanning = false;
            st.state = if st.devices.iter().any(|device| device.connected) {
                BluetoothLinkState::Connected
            } else {
                BluetoothLinkState::Idle
            };
        }
    }

    fn enabled(&self) -> Option<bool> {
        Some(self.state.lock().unwrap_or_else(|e| e.into_inner()).enabled)
    }

    fn state(&self) -> BluetoothLinkState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).state
    }

    fn devices(&self) -> Vec<BluetoothDevice> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_backend_initial_state() {
        let mock = MockBluetoothBackend::new();
        assert_eq!(mock.kind(), BackendKind::Mock);
        assert_eq!(mock.enabled(), Some(true));
        assert_eq!(mock.state(), BluetoothLinkState::Idle);
        let devices = mock.devices();
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].name, "Sony WH-1000XM5");
        assert!(devices[0].paired);
        assert!(!devices[0].connected);
    }

    #[test]
    fn mock_backend_connect_disconnect_and_scan() {
        let mock = MockBluetoothBackend::new();
        assert!(mock.scan().is_ok());
        assert_eq!(mock.state(), BluetoothLinkState::Scanning);
        mock.poll();
        assert_eq!(mock.state(), BluetoothLinkState::Idle);

        assert!(mock.connect("AC:12:34:56:78:9A").is_ok());
        assert_eq!(mock.state(), BluetoothLinkState::Connected);
        let connected = mock
            .devices()
            .into_iter()
            .find(|device| device.connected)
            .expect("a connected device");
        assert_eq!(connected.address, "AC:12:34:56:78:9A");

        assert!(mock.disconnect("AC:12:34:56:78:9A").is_ok());
        assert_eq!(mock.state(), BluetoothLinkState::Idle);
        assert!(mock.devices().iter().all(|device| !device.connected));
    }

    #[test]
    fn mock_backend_rejects_unknown_device_and_disabled_adapter() {
        let mock = MockBluetoothBackend::new();
        assert!(mock.connect("00:00:00:00:00:00").is_err());
        assert!(mock.pair("00:00:00:00:00:00").is_err());

        assert!(mock.set_enabled(false).is_ok());
        assert_eq!(mock.state(), BluetoothLinkState::Disabled);
        assert!(mock.scan().is_err());
        assert!(mock.connect("AC:12:34:56:78:9A").is_err());

        assert!(mock.set_enabled(true).is_ok());
        assert_eq!(mock.state(), BluetoothLinkState::Idle);
    }

    #[test]
    fn mock_backend_pair_and_forget_lifecycle() {
        let mock = MockBluetoothBackend::new();
        let unpaired = "F0:11:22:33:44:55";
        let entry = |mock: &MockBluetoothBackend| {
            mock.devices()
                .into_iter()
                .find(|device| device.address == unpaired)
                .expect("Pixel Buds")
        };
        assert!(!entry(&mock).paired);

        assert!(mock.pair(unpaired).is_ok());
        assert!(entry(&mock).paired);

        assert!(mock.connect(unpaired).is_ok());
        assert!(mock.forget(unpaired).is_ok());
        let forgotten = entry(&mock);
        assert!(!forgotten.paired);
        assert!(!forgotten.connected);
        assert_eq!(mock.state(), BluetoothLinkState::Idle);
    }
}
