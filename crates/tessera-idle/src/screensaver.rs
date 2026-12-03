//! Session-bus `org.freedesktop.ScreenSaver` bridge (ADR-0271).
//!
//! Browsers, Electron apps, and media players that inhibit idle over D-Bus
//! rather than `zwp_idle_inhibit_manager_v1` call `Inhibit`/`UnInhibit` here.
//! The thread owns the cookie registry and reports only "any inhibitor
//! live" to the daemon, which holds one connection-scoped compositor
//! inhibitor while it is true. A caller leaving the bus releases its
//! cookies through `NameOwnerChanged`; losing the bus releases them all.
//! The compositor process never links D-Bus (ADR-0207).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tessera_dbus::{Connection, Message, MessageStream, ObjectHandler, Value};
use tessera_idle::{ScreenSaverInhibitor, ScreenSaverInhibits};

pub const BUS_NAME: &str = "org.freedesktop.ScreenSaver";
pub const INTERFACE: &str = "org.freedesktop.ScreenSaver";
/// Applications use either path; both serve the same registry.
pub const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

const NAME_OWNER_CHANGED_RULE: &str = "type='signal',sender='org.freedesktop.DBus',\
    interface='org.freedesktop.DBus',member='NameOwnerChanged'";

/// What the bridge reports to the daemon's main loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeEvent {
    /// Whether any ScreenSaver inhibitor is live.
    Inhibited(bool),
    /// A caller simulated user activity (`SimulateUserActivity`).
    SimulateUserActivity,
    /// A caller asked to lock the session (`Lock`, e.g. `xdg-screensaver lock`).
    Lock,
}

struct Bridge {
    inhibits: Mutex<ScreenSaverInhibits>,
    events: Sender<BridgeEvent>,
    /// The daemon dropped its receiver: stop serving.
    closed: AtomicBool,
}

impl Bridge {
    fn publish(&self, active: bool) {
        self.send(BridgeEvent::Inhibited(active));
    }

    fn send(&self, event: BridgeEvent) {
        if self.events.send(event).is_err() {
            self.closed.store(true, Ordering::Relaxed);
        }
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, ScreenSaverInhibits> {
        self.inhibits
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn owner_vanished(&self, owner: &str) {
        let (released, active) = {
            let mut registry = self.registry();
            (registry.owner_vanished(owner), registry.is_active())
        };
        if released > 0 {
            log::info!(
                "idle: {owner} left the session bus; released {released} ScreenSaver inhibitor(s)"
            );
            self.publish(active);
        }
    }
}

fn invalid_args(member: &str) -> (String, String) {
    (
        "org.freedesktop.DBus.Error.InvalidArgs".to_owned(),
        format!("{INTERFACE}.{member}: unexpected arguments"),
    )
}

impl ObjectHandler for Bridge {
    fn handle_method_call(
        &self,
        _connection: &Connection,
        message: &Message,
    ) -> Result<Vec<Value>, (String, String)> {
        let member = message.member.as_deref().unwrap_or_default();
        if message
            .interface
            .as_deref()
            .is_some_and(|interface| interface != INTERFACE)
        {
            return Err((
                "org.freedesktop.DBus.Error.UnknownInterface".to_owned(),
                format!("no interface {:?}", message.interface),
            ));
        }
        let Some(owner) = message.sender.clone() else {
            return Err(invalid_args(member));
        };
        match member {
            "Inhibit" => {
                let [Value::String(application), Value::String(reason)] = message.body.as_slice()
                else {
                    return Err(invalid_args(member));
                };
                let cookie = self.registry().inhibit(ScreenSaverInhibitor {
                    owner: owner.clone(),
                    application: application.clone(),
                    reason: reason.clone(),
                });
                log::info!("idle: {application} ({owner}) inhibits the screensaver: {reason}");
                self.publish(true);
                Ok(vec![Value::Uint32(cookie)])
            }
            "UnInhibit" => {
                let [Value::Uint32(cookie)] = message.body.as_slice() else {
                    return Err(invalid_args(member));
                };
                let (released, active) = {
                    let mut registry = self.registry();
                    (registry.uninhibit(&owner, *cookie), registry.is_active())
                };
                if released {
                    log::info!("idle: {owner} released ScreenSaver inhibitor {cookie}");
                    self.publish(active);
                }
                Ok(Vec::new())
            }
            // The compositor owns blanking; there is no separate saver.
            "GetActive" => Ok(vec![Value::Bool(false)]),
            "GetActiveTime" => Ok(vec![Value::Uint32(0)]),
            // Activity simulation is how some players keep a screen awake:
            // forward it to the compositor's scoped IPC so idle timers reset.
            "SimulateUserActivity" => {
                log::debug!("idle: {owner} simulated user activity over ScreenSaver");
                self.send(BridgeEvent::SimulateUserActivity);
                Ok(Vec::new())
            }
            "Lock" => {
                log::info!("idle: {owner} requested a session lock over ScreenSaver");
                self.send(BridgeEvent::Lock);
                Ok(Vec::new())
            }
            _ => Err((
                "org.freedesktop.DBus.Error.UnknownMethod".to_owned(),
                format!("{INTERFACE}.{member} is not implemented"),
            )),
        }
    }
}

/// Serve the bridge on `connection` until the bus connection ends. Returns
/// `Ok(false)` when the daemon is gone and the bridge should stop, `Ok(true)`
/// when the bus connection ended and may be re-established.
pub fn serve(connection: &Connection, events: &Sender<BridgeEvent>) -> tessera_dbus::Result<bool> {
    let bridge = Arc::new(Bridge {
        inhibits: Mutex::new(ScreenSaverInhibits::default()),
        events: events.clone(),
        closed: AtomicBool::new(false),
    });
    for path in PATHS {
        connection.register_object(path, bridge.clone());
    }
    let stream = MessageStream::for_match_rule(connection, NAME_OWNER_CHANGED_RULE)?;
    match connection.request_name(BUS_NAME)? {
        1 | 4 => log::info!("idle: serving {BUS_NAME} on the session bus"),
        _ => log::info!("idle: another service owns {BUS_NAME}; queued for ownership"),
    }
    while let Some(signal) = stream.next() {
        if let [
            Value::String(name),
            Value::String(_old),
            Value::String(new_owner),
        ] = signal.body.as_slice()
            && new_owner.is_empty()
            && name.starts_with(':')
        {
            bridge.owner_vanished(name);
        }
        if bridge.closed.load(Ordering::Relaxed) {
            return Ok(false);
        }
    }
    Ok(!bridge.closed.load(Ordering::Relaxed))
}

/// Run the bridge on the session bus in a background thread, reconnecting
/// when the bus goes away. Every lost connection reports "inactive": its
/// callers can no longer reach their cookies.
pub fn spawn(events: Sender<BridgeEvent>) {
    let _ = std::thread::Builder::new()
        .name("tessera-idle-screensaver".into())
        .spawn(move || {
            loop {
                let keep_running = match Connection::session() {
                    Ok(connection) => serve(&connection, &events).unwrap_or_else(|error| {
                        log::warn!("idle: {BUS_NAME} bridge stopped: {error}");
                        true
                    }),
                    Err(error) => {
                        log::debug!("idle: no session bus for {BUS_NAME}: {error}");
                        true
                    }
                };
                if !keep_running || events.send(BridgeEvent::Inhibited(false)).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::sync::mpsc;

    /// A private session bus for one test; killed on drop.
    struct PrivateBus {
        child: std::process::Child,
        address: String,
    }

    impl PrivateBus {
        fn start() -> Option<Self> {
            let mut child = std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()?;
            let mut line = String::new();
            std::io::BufReader::new(child.stdout.take()?)
                .read_line(&mut line)
                .ok()?;
            let address = line.trim().to_owned();
            (!address.is_empty()).then_some(Self { child, address })
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn expect(events: &mpsc::Receiver<BridgeEvent>, event: BridgeEvent) {
        let got = events
            .recv_timeout(Duration::from_secs(5))
            .expect("bridge reported a state change");
        assert_eq!(got, event);
    }

    fn call(connection: &Connection, member: &str, body: &impl tessera_dbus::ToArgs) -> Message {
        connection
            .call_method(Some(BUS_NAME), PATHS[0], Some(INTERFACE), member, body)
            .expect("ScreenSaver call")
    }

    #[test]
    fn test_inv_arch_167_inhibit_cookie_lifecycle_and_disconnect_cleanup() {
        let Some(bus) = PrivateBus::start() else {
            eprintln!("skipping: dbus-daemon is not available");
            return;
        };
        let (events_tx, events) = mpsc::channel();
        let server = Connection::address(&bus.address).expect("bridge bus connection");
        std::thread::spawn(move || serve(&server, &events_tx));
        // Wait for the name to be owned before calling it.
        let probe = Connection::address(&bus.address).expect("probe connection");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while tessera_dbus::fdo::get_name_owner(&probe, BUS_NAME).is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "bridge never owned its name"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // Inhibit returns a non-zero cookie and activates the hold.
        let player = Connection::address(&bus.address).expect("player connection");
        let reply = call(&player, "Inhibit", &("mpv", "playing video"));
        let [Value::Uint32(cookie)] = reply.body.as_slice() else {
            panic!("unexpected Inhibit reply {:?}", reply.body);
        };
        assert_ne!(*cookie, 0);
        expect(&events, BridgeEvent::Inhibited(true));

        // Another peer cannot release the player's cookie.
        call(&probe, "UnInhibit", &(*cookie,));
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());

        // The owner can, and the hold goes inactive.
        call(&player, "UnInhibit", &(*cookie,));
        expect(&events, BridgeEvent::Inhibited(false));

        // A caller that disconnects without UnInhibit is cleaned up.
        let browser = Connection::address(&bus.address).expect("browser connection");
        call(&browser, "Inhibit", &("browser", "fullscreen video"));
        expect(&events, BridgeEvent::Inhibited(true));
        drop(browser);
        expect(&events, BridgeEvent::Inhibited(false));

        // The second object path serves the same registry.
        let reply = player
            .call_method(Some(BUS_NAME), PATHS[1], Some(INTERFACE), "GetActive", &())
            .expect("GetActive on /ScreenSaver");
        assert_eq!(reply.body, vec![Value::Bool(false)]);

        // Activity simulation and Lock both reach the daemon.
        call(&player, "SimulateUserActivity", &());
        expect(&events, BridgeEvent::SimulateUserActivity);
        call(&player, "Lock", &());
        expect(&events, BridgeEvent::Lock);
    }
}
