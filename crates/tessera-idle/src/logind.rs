//! logind sleep integration and delay inhibitor.

use std::sync::mpsc::Sender;
use std::time::Duration;

use tessera_dbus::{Connection, FromArgs, MessageStream, OwnedFd, OwnedObjectPath, Proxy, Value};

const DESTINATION: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const INTERFACE: &str = "org.freedesktop.login1.Manager";
const SESSION_INTERFACE: &str = "org.freedesktop.login1.Session";
const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepEvent {
    Preparing,
    Resumed,
    Lock,
    /// Whether logind currently reports an active `idle` block inhibitor
    /// (for example `org.freedesktop.portal.Inhibit` or `systemd-inhibit --what=idle`).
    IdleInhibited(bool),
}

/// Whether a colon-separated logind `BlockInhibited` string includes `idle`.
pub fn block_inhibited_has_idle(value: &str) -> bool {
    value.split(':').any(|what| what == "idle")
}

fn value_as_str(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text.as_str()),
        Value::Variant(inner) => value_as_str(inner),
        _ => None,
    }
}

/// Extract a `BlockInhibited` update from an `org.freedesktop.DBus.Properties.PropertiesChanged`
/// body for `org.freedesktop.login1.Manager`.
///
/// Returns `Some(Some(inhibited))` when `BlockInhibited` is present in the
/// changed dict, `Some(None)` when it was invalidated and must be re-queried,
/// and `None` when the signal does not affect `BlockInhibited`.
fn parse_block_inhibited_change(body: &[Value]) -> Option<Option<bool>> {
    let [
        Value::String(iface),
        Value::Array(_, changed),
        Value::Array(_, invalidated),
    ] = body
    else {
        return None;
    };
    if iface != INTERFACE {
        return None;
    }
    for entry in changed {
        if let Value::DictEntry(key, value) = entry
            && value_as_str(key) == Some("BlockInhibited")
            && let Some(text) = value_as_str(value)
        {
            return Some(Some(block_inhibited_has_idle(text)));
        }
    }
    if invalidated
        .iter()
        .any(|name| value_as_str(name) == Some("BlockInhibited"))
    {
        return Some(None);
    }
    None
}

fn query_logind_idle_inhibited(connection: &Connection) -> tessera_dbus::Result<bool> {
    let manager = Proxy::new(connection, DESTINATION, PATH, INTERFACE);
    let value: String = manager.get_property("BlockInhibited")?;
    Ok(block_inhibited_has_idle(&value))
}

pub fn acquire_delay_inhibitor() -> tessera_dbus::Result<OwnedFd> {
    let connection = Connection::system()?;
    let proxy = Proxy::new(&connection, DESTINATION, PATH, INTERFACE);
    proxy.call(
        "Inhibit",
        &(
            "sleep",
            "tessera-idle",
            "Lock the Tessera session before sleep",
            "delay",
        ),
    )
}

/// Broadcast the freedesktop-standard session lock: call `LockSession()`
/// on this process's own logind session so every subscriber of the
/// `Session.Lock` signal — secret vaults, keyrings, agents — sees the
/// same authoritative "the session is locked" event the idle policy just
/// made true. `SetLockedHint(true)` follows on the same thread:
/// logind's `LockSession()` only emits the signal, the hint property is
/// the DE's to set (`loginctl` and tools read it).
///
/// Fire-and-forget on its own thread exactly like `suspend_async`: the
/// secure frame must not wait on a system-bus round trip, and a missing
/// bus or session (nested/remote) is logged, never fatal.
pub fn lock_session_async() {
    let _ = std::thread::Builder::new()
        .name("tessera-idle-lock-session".into())
        .spawn(|| {
            if let Err(error) = session_call("LockSession") {
                log::warn!("idle: logind LockSession broadcast failed: {error}");
            }
            if let Err(error) = session_hint(true) {
                log::warn!("idle: logind SetLockedHint(true) failed: {error}");
            }
        });
}

/// Announce the session's return after an authenticated unlock:
/// `UnlockSession()` on the own session, mirroring [`lock_session_async`],
/// and the matching locked hint.
pub fn unlock_session_async() {
    let _ = std::thread::Builder::new()
        .name("tessera-idle-unlock-session".into())
        .spawn(|| {
            if let Err(error) = session_call("UnlockSession") {
                log::warn!("idle: logind UnlockSession broadcast failed: {error}");
            }
            if let Err(error) = session_hint(false) {
                log::warn!("idle: logind SetLockedHint(false) failed: {error}");
            }
        });
}

/// Resolve the graphical session object path and call `member` on the
/// `org.freedesktop.login1.Session` interface.
///
/// Prefers `$XDG_SESSION_ID` (imported into the user-manager environment
/// by `tessera`): compositor children run as user services outside
/// the session scope's cgroup, where `GetSessionByPID` resolves to the
/// class=manager session — which logind exempts from locking. The PID
/// fallback covers environments without the variable.
fn session_call(member: &str) -> tessera_dbus::Result<()> {
    let (connection, session_path) = session_proxy_parts()?;
    let session = Proxy::new(
        &connection,
        DESTINATION,
        session_path.as_str(),
        SESSION_INTERFACE,
    );
    session.call(member, &())
}

/// Set the session's `LockedHint` property (see [`lock_session_async`]).
fn session_hint(locked: bool) -> tessera_dbus::Result<()> {
    let (connection, session_path) = session_proxy_parts()?;
    let session = Proxy::new(
        &connection,
        DESTINATION,
        session_path.as_str(),
        SESSION_INTERFACE,
    );
    session.call("SetLockedHint", &(locked,))
}

/// The shared system-bus connection and this session's object path.
type SessionParts = tessera_dbus::Result<(Connection, OwnedObjectPath)>;

fn session_proxy_parts() -> SessionParts {
    let connection = Connection::system()?;
    let manager = Proxy::new(&connection, DESTINATION, PATH, INTERFACE);
    let session_path = match std::env::var("XDG_SESSION_ID") {
        Ok(id) if !id.is_empty() => manager.call("GetSession", &(id.as_str(),))?,
        _ => manager.call("GetSessionByPID", &(std::process::id(),))?,
    };
    Ok((connection, session_path))
}

pub fn spawn_signal_monitor(events: Sender<SleepEvent>) {
    let _ = std::thread::Builder::new()
        .name("tessera-idle-logind".into())
        .spawn(move || {
            loop {
                match monitor(&events) {
                    Ok(false) => break,
                    Ok(true) => {
                        log::warn!("idle: logind sleep monitor ended; reconnecting");
                    }
                    Err(error) => {
                        log::warn!("idle: logind sleep monitor unavailable: {error}");
                    }
                }
                if events.send(SleepEvent::IdleInhibited(false)).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
}

pub fn suspend_async() {
    let _ = std::thread::Builder::new()
        .name("tessera-idle-suspend".into())
        .spawn(|| {
            let result = (|| -> tessera_dbus::Result<()> {
                let connection = Connection::system()?;
                let proxy = Proxy::new(&connection, DESTINATION, PATH, INTERFACE);
                proxy.call("Suspend", &(false,))
            })();
            if let Err(error) = result {
                log::warn!("idle: logind suspend request failed: {error}");
            }
        });
}

/// Return `false` when the policy process has gone away and the monitor
/// should terminate; `true` means the D-Bus stream ended and can reconnect.
fn monitor(events: &Sender<SleepEvent>) -> tessera_dbus::Result<bool> {
    let connection = Connection::system()?;
    let own_session_path = session_proxy_parts()
        .ok()
        .map(|(_, path)| path.as_str().to_string());
    let rule = format!("type='signal',sender='{DESTINATION}'");
    let stream = MessageStream::for_match_rule(&connection, rule.as_str())?;
    let mut last_idle_inhibited = match query_logind_idle_inhibited(&connection) {
        Ok(inhibited) => {
            if events.send(SleepEvent::IdleInhibited(inhibited)).is_err() {
                return Ok(false);
            }
            inhibited
        }
        Err(error) => {
            log::debug!("idle: could not query initial logind BlockInhibited: {error}");
            false
        }
    };
    while let Some(message) = stream.next() {
        let interface = message.interface.as_deref();
        let member = message.member.as_deref();
        match (interface, member) {
            (Some(INTERFACE), Some("PrepareForSleep")) => {
                let Ok(preparing) = bool::from_args(message.body) else {
                    continue;
                };
                if events
                    .send(if preparing {
                        SleepEvent::Preparing
                    } else {
                        SleepEvent::Resumed
                    })
                    .is_err()
                {
                    return Ok(false);
                }
            }
            (Some(SESSION_INTERFACE), Some("Lock")) => {
                let path = message.path.as_ref().map(OwnedObjectPath::as_str);
                if let Some(ref own_path) = own_session_path
                    && path != Some(own_path.as_str())
                {
                    continue;
                }
                if events.send(SleepEvent::Lock).is_err() {
                    return Ok(false);
                }
            }
            (Some(PROPERTIES_INTERFACE), Some("PropertiesChanged")) => {
                if message.path.as_ref().map(OwnedObjectPath::as_str) != Some(PATH) {
                    continue;
                }
                let Some(update) = parse_block_inhibited_change(&message.body) else {
                    continue;
                };
                let inhibited = match update {
                    Some(value) => value,
                    None => match query_logind_idle_inhibited(&connection) {
                        Ok(value) => value,
                        Err(error) => {
                            log::debug!("idle: could not re-query logind BlockInhibited: {error}");
                            continue;
                        }
                    },
                };
                if inhibited != last_idle_inhibited {
                    last_idle_inhibited = inhibited;
                    if events.send(SleepEvent::IdleInhibited(inhibited)).is_err() {
                        return Ok(false);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_inhibited_has_idle_parses_colon_delimited_values() {
        assert!(!block_inhibited_has_idle(""));
        assert!(!block_inhibited_has_idle("sleep"));
        assert!(!block_inhibited_has_idle(
            "shutdown:sleep:handle-lid-switch"
        ));
        assert!(!block_inhibited_has_idle("idle-something"));
        assert!(block_inhibited_has_idle("idle"));
        assert!(block_inhibited_has_idle("sleep:idle"));
        assert!(block_inhibited_has_idle("idle:sleep:shutdown"));
    }

    #[test]
    fn parse_block_inhibited_change_decodes_changed_and_invalidated() {
        let changed_idle = vec![
            Value::String(INTERFACE.to_owned()),
            Value::Array(
                "{sv}".to_owned(),
                vec![Value::DictEntry(
                    Box::new(Value::String("BlockInhibited".to_owned())),
                    Box::new(Value::Variant(Box::new(Value::String(
                        "sleep:idle".to_owned(),
                    )))),
                )],
            ),
            Value::Array("s".to_owned(), Vec::new()),
        ];
        assert_eq!(
            parse_block_inhibited_change(&changed_idle),
            Some(Some(true))
        );

        let changed_sleep_only = vec![
            Value::String(INTERFACE.to_owned()),
            Value::Array(
                "{sv}".to_owned(),
                vec![Value::DictEntry(
                    Box::new(Value::String("BlockInhibited".to_owned())),
                    Box::new(Value::Variant(Box::new(Value::String("sleep".to_owned())))),
                )],
            ),
            Value::Array("s".to_owned(), Vec::new()),
        ];
        assert_eq!(
            parse_block_inhibited_change(&changed_sleep_only),
            Some(Some(false))
        );

        let invalidated = vec![
            Value::String(INTERFACE.to_owned()),
            Value::Array("{sv}".to_owned(), Vec::new()),
            Value::Array(
                "s".to_owned(),
                vec![Value::String("BlockInhibited".to_owned())],
            ),
        ];
        assert_eq!(parse_block_inhibited_change(&invalidated), Some(None));

        let unrelated_iface = vec![
            Value::String(SESSION_INTERFACE.to_owned()),
            Value::Array("{sv}".to_owned(), Vec::new()),
            Value::Array(
                "s".to_owned(),
                vec![Value::String("BlockInhibited".to_owned())],
            ),
        ];
        assert_eq!(parse_block_inhibited_change(&unrelated_iface), None);
    }
}
