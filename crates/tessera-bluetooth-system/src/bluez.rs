//! Native BlueZ (`org.bluez`) backend over the system D-Bus (ADR-0175, ADR-0339).
//!
//! Runs inside `tessera-bluetoothd` on its worker thread, owning the blocking
//! `tessera-dbus` connection and a cached projection of the daemon's managed
//! objects. No BlueZ object path or interface name escapes the cache
//! (`[INV-BT-DAEMON-NEUTRAL]`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tessera_bluetooth::{BackendKind, BluetoothBackend};
use tessera_dbus::{Connection, FromArgs, OwnedObjectPath, Value};
use tessera_desktop::system::{BluetoothDevice, BluetoothKind, BluetoothLinkState};

const BLUEZ_SERVICE: &str = "org.bluez";
const OBJECT_MANAGER_IFACE: &str = "org.freedesktop.DBus.ObjectManager";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
const DEVICE_IFACE: &str = "org.bluez.Device1";

/// Discovery auto-stop window. BlueZ keeps `Discovering` latched until asked
/// to stop, so the service bounds a scan rather than leaving the adapter
/// broadcasting indefinitely (`[INV-BT-BOUNDED-DISCOVERY]`).
const DISCOVERY_WINDOW: Duration = Duration::from_secs(20);

/// How often the worker's `poll` re-reads managed objects while discovery is
/// idle.
const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

fn get_str<'a>(props: &'a HashMap<String, Value>, key: &str) -> Option<&'a str> {
    props.get(key).and_then(Value::as_str)
}

fn get_bool(props: &HashMap<String, Value>, key: &str) -> Option<bool> {
    props.get(key).and_then(Value::as_bool)
}

fn get_u32(props: &HashMap<String, Value>, key: &str) -> Option<u32> {
    props.get(key).and_then(Value::as_u32)
}

/// Map a BlueZ `Icon` name to the daemon-neutral device class.
fn kind_from_icon(icon: &str) -> Option<BluetoothKind> {
    let icon = icon.to_ascii_lowercase();
    if icon.starts_with("audio-") {
        Some(BluetoothKind::Audio)
    } else if icon.starts_with("input-") {
        Some(BluetoothKind::Input)
    } else if icon.starts_with("phone") {
        Some(BluetoothKind::Phone)
    } else if icon.starts_with("computer") {
        Some(BluetoothKind::Computer)
    } else if icon.starts_with("printer")
        || icon.starts_with("scanner")
        || icon.starts_with("camera")
    {
        Some(BluetoothKind::Imaging)
    } else if icon.starts_with("watch") {
        Some(BluetoothKind::Wearable)
    } else {
        None
    }
}

/// Map the Bluetooth "major device class" bits of a Class of Device value.
fn kind_from_class(class: u32) -> BluetoothKind {
    match (class >> 8) & 0x1f {
        0x01 => BluetoothKind::Computer,
        0x02 => BluetoothKind::Phone,
        0x04 => BluetoothKind::Audio,
        0x05 => BluetoothKind::Input,
        0x06 => BluetoothKind::Imaging,
        0x07 => BluetoothKind::Wearable,
        _ => BluetoothKind::Other,
    }
}

fn device_kind(props: &HashMap<String, Value>) -> BluetoothKind {
    get_str(props, "Icon")
        .and_then(kind_from_icon)
        .or_else(|| get_u32(props, "Class").map(kind_from_class))
        .unwrap_or_default()
}

pub struct BluezBackend {
    conn: Connection,
    cache: Arc<Mutex<BluezCache>>,
}

#[derive(Default)]
struct BluezCache {
    adapter_path: Option<String>,
    powered: bool,
    discovering: bool,
    /// Instant the bounded discovery window closes; `None` when not scanning.
    discovery_deadline: Option<Instant>,
    /// Instant of the last managed-object refresh, for the `poll` gate.
    last_refresh: Option<Instant>,
    devices: Vec<BluetoothDevice>,
    paths: HashMap<String, String>,
    failed_refreshes: u8,
}

impl BluezBackend {
    /// Connect to the system bus, probe for a BlueZ adapter, and cache it.
    ///
    /// Fails when the bus is unreachable, BlueZ is not running, or the host
    /// has no adapter — the service then reports Bluetooth as unavailable
    /// rather than fabricating a radio.
    pub fn open() -> Result<Self, String> {
        let conn = Connection::system().map_err(|e| format!("system bus unavailable: {e}"))?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> Result<Self, String> {
        let backend = Self {
            conn,
            cache: Arc::new(Mutex::new(BluezCache::default())),
        };
        backend.refresh()?;
        Ok(backend)
    }

    /// Refresh the cached adapter and device projection from BlueZ.
    pub fn refresh(&self) -> Result<(), String> {
        let reply = self
            .conn
            .call_method(
                Some(BLUEZ_SERVICE),
                "/",
                Some(OBJECT_MANAGER_IFACE),
                "GetManagedObjects",
                &(),
            )
            .map_err(|e| format!("bluez ObjectManager call failed: {e}"))?;

        type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, Value>>>;
        let objects: ManagedObjects = FromArgs::from_args(reply.body)
            .map_err(|e| format!("failed to parse bluez managed objects: {e}"))?;

        // Stay on the same adapter while it exists. ObjectManager returns
        // unordered maps and each radio has its own device namespace.
        let previous = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .adapter_path
            .clone();
        let Some((adapter, props)) = objects
            .iter()
            .filter_map(|(path, interfaces)| Some((path.as_str(), interfaces.get(ADAPTER_IFACE)?)))
            .min_by_key(|(path, _)| (Some(*path) != previous.as_deref(), *path))
        else {
            *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = BluezCache::default();
            return Err("no bluetooth adapter found".into());
        };
        let powered = get_bool(props, "Powered").unwrap_or(false);
        let discovering = get_bool(props, "Discovering").unwrap_or(false);
        let mut devices = Vec::new();
        let mut paths = HashMap::new();
        let prefix = format!("{adapter}/");
        for (path, ifaces) in &objects {
            if !path.as_str().starts_with(&prefix) {
                continue;
            }
            if let Some(props) = ifaces.get(DEVICE_IFACE) {
                let address = get_str(props, "Address").unwrap_or("").to_string();
                if address.is_empty() {
                    continue;
                }
                let name = get_str(props, "Alias")
                    .or_else(|| get_str(props, "Name"))
                    .unwrap_or("")
                    .to_string();
                paths.insert(address.to_ascii_uppercase(), path.as_str().to_owned());
                devices.push(BluetoothDevice {
                    address,
                    name,
                    kind: device_kind(props),
                    connected: get_bool(props, "Connected").unwrap_or(false),
                    paired: get_bool(props, "Paired").unwrap_or(false),
                    trusted: get_bool(props, "Trusted").unwrap_or(false),
                });
            }
        }

        sort_devices(&mut devices);

        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if !powered || !discovering || previous.as_deref() != Some(adapter) {
            cache.discovery_deadline = None;
        }
        cache.paths = paths;
        cache.failed_refreshes = 0;
        cache.adapter_path = Some(adapter.to_owned());
        cache.powered = powered;
        cache.discovering = discovering;
        cache.devices = devices;
        cache.last_refresh = Some(Instant::now());
        Ok(())
    }

    fn adapter_path(&self) -> Result<String, String> {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .adapter_path
            .clone()
            .ok_or_else(|| "no bluetooth adapter found".to_string())
    }

    fn device_path(&self, address: &str) -> Result<String, String> {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .paths
            .get(&address.to_ascii_uppercase())
            .cloned()
            .ok_or_else(|| "unknown Bluetooth device".into())
    }

    fn set_property(
        &self,
        path: &str,
        iface: &str,
        name: &str,
        value: Value,
    ) -> Result<(), String> {
        self.conn
            .call_method(
                Some(BLUEZ_SERVICE),
                path,
                Some(PROPERTIES_IFACE),
                "Set",
                &(iface, name, Value::Variant(Box::new(value))),
            )
            .map_err(|e| format!("bluez set {iface}.{name} failed: {e}"))?;
        Ok(())
    }
}

/// Presentation order: connected first, then paired, then in-range only;
/// stable within a group so the panel does not reshuffle between frames.
fn sort_devices(devices: &mut [BluetoothDevice]) {
    devices.sort_by_key(|device| {
        let rank = if device.connected {
            0
        } else if device.paired {
            1
        } else {
            2
        };
        (
            rank,
            device.name.to_ascii_lowercase(),
            device.address.clone(),
        )
    });
}

impl BluetoothBackend for BluezBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Bluez
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let adapter = self.adapter_path()?;
        self.set_property(&adapter, ADAPTER_IFACE, "Powered", Value::Bool(enabled))?;
        if !enabled {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.discovery_deadline = None;
        }
        self.refresh()?;
        if self.enabled() != Some(enabled) {
            return Err("adapter did not confirm power change".into());
        }
        Ok(())
    }

    fn scan(&self) -> Result<(), String> {
        let adapter = self.adapter_path()?;
        let (powered, own_session) = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            (cache.powered, cache.discovery_deadline.is_some())
        };
        if !powered {
            return Err("bluetooth adapter is powered off".to_string());
        }
        // Discovery is shared. Acquire our own session even when another
        // client has already started one, and release only our session.
        if !own_session {
            self.conn
                .call_method(
                    Some(BLUEZ_SERVICE),
                    adapter.as_str(),
                    Some(ADAPTER_IFACE),
                    "StartDiscovery",
                    &(),
                )
                .map_err(|e| format!("bluez StartDiscovery failed: {e}"))?;
        }
        // Extend (or arm) the bounded window; a repeated request never leaves
        // discovery running forever.
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discovery_deadline = Some(Instant::now() + DISCOVERY_WINDOW);
        self.refresh()
    }

    fn pair(&self, address: &str) -> Result<(), String> {
        let path = self.device_path(address)?;
        self.conn
            .call_method(
                Some(BLUEZ_SERVICE),
                path.as_str(),
                Some(DEVICE_IFACE),
                "Pair",
                &(),
            )
            .map_err(|e| format!("bluez Pair failed: {e}"))?;
        // Pair alone leaves the peer untrusted; trusting it lets BlueZ
        // reconnect on proximity, which is what "connected" means to a user
        // who just paired a headset or keyboard.
        self.set_property(&path, DEVICE_IFACE, "Trusted", Value::Bool(true))?;
        self.refresh()
    }

    fn connect(&self, address: &str) -> Result<(), String> {
        let path = self.device_path(address)?;
        self.conn
            .call_method(
                Some(BLUEZ_SERVICE),
                path.as_str(),
                Some(DEVICE_IFACE),
                "Connect",
                &(),
            )
            .map_err(|e| format!("bluez Connect failed: {e}"))?;
        self.refresh()
    }

    fn disconnect(&self, address: &str) -> Result<(), String> {
        let path = self.device_path(address)?;
        self.conn
            .call_method(
                Some(BLUEZ_SERVICE),
                path.as_str(),
                Some(DEVICE_IFACE),
                "Disconnect",
                &(),
            )
            .map_err(|e| format!("bluez Disconnect failed: {e}"))?;
        self.refresh()
    }

    fn forget(&self, address: &str) -> Result<(), String> {
        let adapter = self.adapter_path()?;
        self.conn
            .call_method(
                Some(BLUEZ_SERVICE),
                adapter.as_str(),
                Some(ADAPTER_IFACE),
                "RemoveDevice",
                &(OwnedObjectPath::try_from(self.device_path(address)?)
                    .map_err(|e| format!("invalid device path: {e}"))?,),
            )
            .map_err(|e| format!("bluez RemoveDevice failed: {e}"))?;
        self.refresh()
    }

    fn poll(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        // Close an expired discovery window before refreshing, so the read
        // below observes `Discovering = false` again.
        let mut stopped = false;
        if let Some(deadline) = cache.discovery_deadline
            && Instant::now() >= deadline
        {
            if let Some(adapter) = cache.adapter_path.clone() {
                // Keep the expired deadline on failure so a transient refusal
                // cannot orphan our discovery session. A refresh clears it if
                // the daemon already stopped or the adapter disappeared.
                stopped = self
                    .conn
                    .call_method(
                        Some(BLUEZ_SERVICE),
                        adapter.as_str(),
                        Some(ADAPTER_IFACE),
                        "StopDiscovery",
                        &(),
                    )
                    .is_ok();
            }
            if stopped {
                cache.discovery_deadline = None;
            }
        }
        let scanning = cache.discovery_deadline.is_some() || cache.discovering;
        let due = cache
            .last_refresh
            .map(|last| last.elapsed() >= REFRESH_INTERVAL)
            .unwrap_or(true);
        drop(cache);
        if (stopped || scanning || due)
            && let Err(error) = self.refresh()
        {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.failed_refreshes += 1;
            cache.last_refresh = Some(Instant::now());
            if cache.failed_refreshes >= 3 {
                log::warn!("Bluetooth provider lost: {error}");
                *cache = BluezCache::default();
            }
        }
    }

    fn enabled(&self) -> Option<bool> {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.adapter_path.as_ref().map(|_| cache.powered)
    }

    fn state(&self) -> BluetoothLinkState {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.adapter_path.is_none() {
            return BluetoothLinkState::Unavailable;
        }
        if !cache.powered {
            return BluetoothLinkState::Disabled;
        }
        if cache.discovery_deadline.is_some() || cache.discovering {
            return BluetoothLinkState::Scanning;
        }
        if cache.devices.iter().any(|device| device.connected) {
            return BluetoothLinkState::Connected;
        }
        BluetoothLinkState::Idle
    }

    fn devices(&self) -> Vec<BluetoothDevice> {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .clone()
    }
}

impl Drop for BluezBackend {
    fn drop(&mut self) {
        let adapter = {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache
                .discovery_deadline
                .take()
                .and_then(|_| cache.adapter_path.clone())
        };
        if let Some(adapter) = adapter {
            let _ = self.conn.call_method(
                Some(BLUEZ_SERVICE),
                adapter.as_str(),
                Some(ADAPTER_IFACE),
                "StopDiscovery",
                &(),
            );
        }
    }
}

#[cfg(test)]
mod tests;
