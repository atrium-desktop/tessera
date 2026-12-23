//! Exercise the production D-Bus codec on an isolated bus. No host adapter.

use super::*;
use tessera_dbus::{Message, ObjectHandler, ToValue};
use tessera_test_support::dbus::PrivateBus;

const RADIO: &str = "/org/bluez/hci0";
const PEER: &str = "/org/bluez/hci0/opaque";
const ADDRESS: &str = "AA:BB:CC:DD:EE:01";

#[derive(Default)]
struct Service {
    absent: bool,
    powered: bool,
    paired: bool,
    trusted: bool,
    connected: bool,
    removed: bool,
    starts: usize,
    stops: usize,
    refuse_stop: bool,
}

fn variant(v: Value) -> Value {
    Value::Variant(Box::new(v))
}

impl Service {
    fn objects(&self) -> Value {
        let mut objects = HashMap::new();
        let mut insert = |path: &str, interface: &str, props: HashMap<&str, Value>| {
            objects.insert(
                OwnedObjectPath::try_from(path.to_owned()).unwrap(),
                HashMap::from([(
                    interface.to_owned(),
                    props
                        .into_iter()
                        .map(|(k, v)| (k.to_owned(), variant(v)))
                        .collect::<HashMap<_, _>>(),
                )]),
            );
        };
        if !self.absent {
            // A second radio has a device outside the selected namespace.
            for path in [RADIO, "/org/bluez/hci1"] {
                insert(
                    path,
                    ADAPTER_IFACE,
                    HashMap::from([
                        ("Powered", Value::Bool(self.powered)),
                        // Another client is already discovering.
                        ("Discovering", Value::Bool(true)),
                    ]),
                );
            }
            insert(
                "/org/bluez/hci1/other",
                DEVICE_IFACE,
                HashMap::from([("Address", Value::String("AA:BB:CC:DD:EE:02".into()))]),
            );
            if !self.removed {
                insert(
                    PEER,
                    DEVICE_IFACE,
                    HashMap::from([
                        ("Address", Value::String(ADDRESS.into())),
                        ("Alias", Value::String("Headphones".into())),
                        ("Paired", Value::Bool(self.paired)),
                        ("Trusted", Value::Bool(self.trusted)),
                        ("Connected", Value::Bool(self.connected)),
                    ]),
                );
            }
        }
        objects.to_value()
    }
}

struct Handler(Arc<Mutex<Service>>);

impl ObjectHandler for Handler {
    fn handle_method_call(
        &self,
        _: &Connection,
        msg: &Message,
    ) -> Result<Vec<Value>, (String, String)> {
        let mut s = self.0.lock().unwrap();
        let path = msg
            .path
            .as_ref()
            .map(OwnedObjectPath::as_str)
            .unwrap_or_default();
        match (
            path,
            msg.interface.as_deref(),
            msg.member.as_deref(),
            msg.body.as_slice(),
        ) {
            ("/", Some(OBJECT_MANAGER_IFACE), Some("GetManagedObjects"), []) => {
                return Ok(vec![s.objects()]);
            }
            (
                RADIO,
                Some(PROPERTIES_IFACE),
                Some("Set"),
                [Value::String(i), Value::String(k), Value::Variant(v)],
            ) if i == ADAPTER_IFACE && k == "Powered" && v.as_bool().is_some() => {
                s.powered = v.as_bool().unwrap()
            }
            (
                PEER,
                Some(PROPERTIES_IFACE),
                Some("Set"),
                [Value::String(i), Value::String(k), Value::Variant(v)],
            ) if i == DEVICE_IFACE && k == "Trusted" && s.paired && v.as_bool() == Some(true) => {
                s.trusted = true
            }
            (PEER, Some(DEVICE_IFACE), Some("Pair"), []) => s.paired = true,
            (PEER, Some(DEVICE_IFACE), Some("Connect"), []) if s.paired => s.connected = true,
            (PEER, Some(DEVICE_IFACE), Some("Disconnect"), []) => s.connected = false,
            (RADIO, Some(ADAPTER_IFACE), Some("RemoveDevice"), [Value::ObjectPath(peer)])
                if peer.as_str() == PEER =>
            {
                s.removed = true
            }
            (RADIO, Some(ADAPTER_IFACE), Some("StartDiscovery"), []) => s.starts += 1,
            (RADIO, Some(ADAPTER_IFACE), Some("StopDiscovery"), []) => {
                s.stops += 1;
                if std::mem::take(&mut s.refuse_stop) {
                    return Err(("org.bluez.Error.Failed".into(), "retry".into()));
                }
            }
            _ => {
                return Err((
                    "org.bluez.Error.Rejected".into(),
                    "rejected method or arguments".into(),
                ));
            }
        }
        Ok(vec![])
    }
}

fn with_bus(test: impl FnOnce(BluezBackend, Arc<Mutex<Service>>)) {
    let bus = PrivateBus::start().expect("dbus-daemon required");
    let server = Connection::address(bus.address()).unwrap();
    let state = Arc::new(Mutex::new(Service::default()));
    for path in ["/", RADIO, PEER] {
        server.register_object(path, Arc::new(Handler(state.clone())));
    }
    server.request_name(BLUEZ_SERVICE).unwrap();
    let client = Connection::address(bus.address()).unwrap();
    test(BluezBackend::from_connection(client).unwrap(), state);
}

#[test]
fn private_bus_device_lifecycle_uses_reported_paths_and_one_adapter() {
    with_bus(|bt, service| {
        assert_eq!(bt.kind(), BackendKind::Bluez);
        assert_eq!(bt.enabled(), Some(false));
        assert!(bt.scan().is_err());
        bt.set_enabled(true).unwrap();
        assert_eq!(bt.devices().len(), 1);
        assert_eq!(bt.devices()[0].name, "Headphones");
        assert!(bt.connect(ADDRESS).is_err());
        assert!(!bt.devices()[0].connected);
        bt.pair(ADDRESS).unwrap();
        assert!(bt.devices()[0].paired && bt.devices()[0].trusted);
        bt.connect(ADDRESS).unwrap();
        assert!(bt.devices()[0].connected);
        bt.disconnect(ADDRESS).unwrap();
        assert!(!bt.devices()[0].connected);
        bt.forget(ADDRESS).unwrap();
        assert!(bt.devices().is_empty());
        assert!(bt.pair(ADDRESS).is_err());
        bt.set_enabled(false).unwrap();
        assert_eq!(bt.state(), BluetoothLinkState::Disabled);
        service.lock().unwrap().absent = true;
        assert!(bt.refresh().is_err());
        assert_eq!(bt.enabled(), None);
        assert_eq!(bt.state(), BluetoothLinkState::Unavailable);
    });
}

#[test]
fn private_bus_discovery_owns_one_session_and_retries_a_refused_stop() {
    with_bus(|bt, service| {
        bt.set_enabled(true).unwrap();
        bt.poll();
        assert_eq!(service.lock().unwrap().stops, 0);
        bt.scan().unwrap();
        bt.scan().unwrap();
        assert_eq!(service.lock().unwrap().starts, 1);
        service.lock().unwrap().refuse_stop = true;
        bt.cache.lock().unwrap().discovery_deadline = Some(Instant::now());
        bt.poll();
        bt.poll();
        bt.poll();
        assert_eq!(service.lock().unwrap().stops, 2);
        assert!(bt.cache.lock().unwrap().discovery_deadline.is_none());
    });
}

#[test]
#[ignore = "requires a powered, idle BlueZ adapter and starts discovery"]
fn live_bluez_discovery() {
    let bt = BluezBackend::open().expect("BlueZ adapter required");
    assert_eq!(bt.enabled(), Some(true));
    assert_ne!(bt.state(), BluetoothLinkState::Scanning);
    eprintln!("initial device count {}", bt.devices().len());
    bt.scan().expect("StartDiscovery");
    assert_eq!(bt.state(), BluetoothLinkState::Scanning);
    let start = Instant::now();
    while bt.state() == BluetoothLinkState::Scanning {
        assert!(start.elapsed() < Duration::from_secs(25));
        std::thread::sleep(Duration::from_millis(250));
        bt.poll();
    }
    eprintln!("final device count {}", bt.devices().len());
    assert_eq!(bt.enabled(), Some(true));
    assert!(start.elapsed() >= Duration::from_secs(19));
}
