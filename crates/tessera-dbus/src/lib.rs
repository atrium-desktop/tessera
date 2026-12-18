//! Minimal synchronous D-Bus v1 wire-protocol client and object dispatcher.
//!
//! Each [`Connection`] splits its Unix socket into an independent writer half
//! (guarded by a short-lived mutex) and a dedicated background reader thread
//! that demultiplexes incoming frames to:
//! - waiting [`Connection::call_method`] callers (matched by `reply_serial`),
//! - active [`MessageStream`] signal subscribers, and
//! - a dedicated method-call dispatcher thread for registered [`ObjectHandler`]s.
//!
//! Because blocking reads never hold the writer lock, `call_method`,
//! `emit_signal`, `MessageStream::next`, and re-entrant calls from inside an
//! `ObjectHandler` may all run concurrently on the same [`Connection`] without
//! deadlocking or stealing each other's replies.

pub mod transport;
pub mod wire;

use std::collections::HashMap;
use std::fmt;
use std::io;
pub use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread;

use transport::{
    Transport, TransportError, TransportReader, TransportWriter, authenticate, connect_address,
};
pub use wire::{
    FromArgs, FromValue, Message, MessageType, OwnedObjectPath, ToArgs, ToValue, Value, WireError,
};

pub type Result<T> = std::result::Result<T, Error>;

/// D-Bus header flag: caller does not expect a reply to a method call.
const FLAG_NO_REPLY_EXPECTED: u8 = 0x01;

/// D-Bus error type.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Wire(WireError),
    MethodError {
        name: String,
        detail: Option<String>,
    },
    Disconnected,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "D-Bus I/O error: {e}"),
            Self::Wire(e) => write!(f, "D-Bus wire error: {e}"),
            Self::MethodError { name, detail } => match detail {
                Some(d) => write!(f, "D-Bus method error {name}: {d}"),
                None => write!(f, "D-Bus method error {name}"),
            },
            Self::Disconnected => write!(f, "D-Bus connection closed"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Wire(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<WireError> for Error {
    fn from(e: WireError) -> Self {
        Self::Wire(e)
    }
}

impl From<TransportError> for Error {
    fn from(e: TransportError) -> Self {
        match e {
            TransportError::Io(io) => Self::Io(io),
            TransportError::Wire(w) => Self::Wire(w),
        }
    }
}

/// Trait implemented by exported D-Bus objects.
pub trait ObjectHandler: Send + Sync {
    fn handle_method_call(
        &self,
        conn: &Connection,
        msg: &Message,
    ) -> std::result::Result<Vec<Value>, (String, String)>;
}

struct SignalFilter {
    interface: Option<String>,
    member: Option<String>,
    path: Option<String>,
}

impl SignalFilter {
    fn from_match_rule(rule: &str) -> Self {
        let mut interface = None;
        let mut member = None;
        let mut path = None;
        for part in rule.split(',') {
            let part = part.trim();
            if let Some(v) = part.strip_prefix("interface=") {
                interface = Some(v.trim_matches('\'').to_string());
            } else if let Some(v) = part.strip_prefix("member=") {
                member = Some(v.trim_matches('\'').to_string());
            } else if let Some(v) = part.strip_prefix("path=") {
                path = Some(v.trim_matches('\'').to_string());
            }
        }
        Self {
            interface,
            member,
            path,
        }
    }

    fn matches(&self, msg: &Message) -> bool {
        if msg.msg_type != MessageType::Signal {
            return false;
        }
        if let Some(ref iface) = self.interface
            && msg.interface.as_deref() != Some(iface.as_str())
        {
            return false;
        }
        if let Some(ref mem) = self.member
            && msg.member.as_deref() != Some(mem.as_str())
        {
            return false;
        }
        if let Some(ref p) = self.path
            && msg.path.as_ref().map(OwnedObjectPath::as_str) != Some(p.as_str())
        {
            return false;
        }
        true
    }
}

struct SignalSubscription {
    id: u64,
    filter: SignalFilter,
    tx: mpsc::Sender<Message>,
}

struct Shared {
    writer: Mutex<TransportWriter>,
    next_serial: AtomicU32,
    unique_name: Mutex<Option<String>>,
    objects: Mutex<HashMap<String, Arc<dyn ObjectHandler>>>,
    pending_calls: Mutex<HashMap<u32, mpsc::Sender<Result<Message>>>>,
    streams: Mutex<Vec<SignalSubscription>>,
    next_stream_id: AtomicU64,
    disconnected: AtomicBool,
}

impl Shared {
    fn alloc_serial(&self) -> u32 {
        self.next_serial.fetch_add(1, Ordering::Relaxed)
    }

    fn send_message(&self, msg: &Message) -> Result<()> {
        lock_or_recover(&self.writer).send_message(msg)?;
        Ok(())
    }

    fn mark_disconnected(&self) {
        self.disconnected.store(true, Ordering::Release);
        let pending = std::mem::take(&mut *lock_or_recover(&self.pending_calls));
        for (_, tx) in pending {
            let _ = tx.send(Err(Error::Disconnected));
        }
        lock_or_recover(&self.streams).clear();
        lock_or_recover(&self.objects).clear();
    }
}

/// RAII owner guard: shutting down the socket when the last external
/// [`Connection`] / [`MessageStream`] drops wakes the reader thread so both
/// background threads exit cleanly without leaks.
struct ConnectionGuard {
    shared: Arc<Shared>,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.shared.mark_disconnected();
        lock_or_recover(&self.shared.writer).shutdown();
    }
}

/// Thread-safe synchronous D-Bus connection.
#[derive(Clone)]
pub struct Connection {
    guard: Arc<ConnectionGuard>,
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn reader_loop(
    mut reader: TransportReader,
    shared: Arc<Shared>,
    method_call_tx: mpsc::Sender<Message>,
) {
    while let Ok(msg) = reader.read_message() {
        match msg.msg_type {
            MessageType::MethodReturn | MessageType::Error => {
                if let Some(reply_serial) = msg.reply_serial {
                    let waiter = lock_or_recover(&shared.pending_calls).remove(&reply_serial);
                    if let Some(tx) = waiter {
                        let _ = tx.send(Ok(msg));
                    }
                }
            }
            MessageType::Signal => {
                let mut streams = lock_or_recover(&shared.streams);
                streams.retain(|sub| {
                    if sub.filter.matches(&msg) {
                        sub.tx.send(msg.clone()).is_ok()
                    } else {
                        true
                    }
                });
            }
            MessageType::MethodCall => {
                let _ = method_call_tx.send(msg);
            }
        }
    }
    shared.mark_disconnected();
}

fn dispatch_loop(
    shared: Arc<Shared>,
    weak_guard: Weak<ConnectionGuard>,
    method_call_rx: mpsc::Receiver<Message>,
) {
    while let Ok(msg) = method_call_rx.recv() {
        let Some(guard) = weak_guard.upgrade() else {
            break;
        };
        let handler = msg
            .path
            .as_ref()
            .and_then(|p| lock_or_recover(&shared.objects).get(p.as_str()).cloned());
        let conn = Connection { guard };
        if let Some(handler) = handler {
            let reply_serial = msg.serial;
            let dest = msg.sender.clone();
            let result = handler.handle_method_call(&conn, &msg);
            if (msg.flags & FLAG_NO_REPLY_EXPECTED) == 0 {
                let serial = shared.alloc_serial();
                let response = match result {
                    Ok(body) => Message::method_return(serial, reply_serial, dest.as_deref(), body),
                    Err((err_name, err_msg)) => Message::error_reply(
                        serial,
                        reply_serial,
                        dest.as_deref(),
                        &err_name,
                        &err_msg,
                    ),
                };
                let _ = shared.send_message(&response);
            }
        } else if (msg.flags & FLAG_NO_REPLY_EXPECTED) == 0 {
            let path = msg.path.as_ref().map_or("<none>", OwnedObjectPath::as_str);
            let serial = shared.alloc_serial();
            let response = Message::error_reply(
                serial,
                msg.serial,
                msg.sender.as_deref(),
                "org.freedesktop.DBus.Error.UnknownObject",
                &format!("No such object path '{path}'"),
            );
            let _ = shared.send_message(&response);
        }
    }
}

impl Connection {
    /// Connect to the session bus (`$DBUS_SESSION_BUS_ADDRESS`).
    pub fn session() -> Result<Self> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "DBUS_SESSION_BUS_ADDRESS is not set",
            )
        })?;
        Self::address(&addr)
    }

    /// Connect to the system bus (`$DBUS_SYSTEM_BUS_ADDRESS` or `/run/dbus/system_bus_socket`).
    pub fn system() -> Result<Self> {
        let addr = std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
            .unwrap_or_else(|_| "unix:path=/run/dbus/system_bus_socket".to_string());
        Self::address(&addr)
    }

    /// Connect to an explicit D-Bus address string.
    pub fn address(addr: &str) -> Result<Self> {
        let mut stream = connect_address(addr)?;
        authenticate(&mut stream)?;
        let conn = Self::from_authenticated_stream(stream)?;
        let reply = conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "Hello",
            &(),
        )?;
        let name: String = FromArgs::from_args(reply.body)?;
        *lock_or_recover(&conn.shared().unique_name) = Some(name);
        Ok(conn)
    }

    fn from_authenticated_stream(stream: UnixStream) -> Result<Self> {
        let (reader, writer) = Transport::new(stream).split()?;
        let shared = Arc::new(Shared {
            writer: Mutex::new(writer),
            next_serial: AtomicU32::new(1),
            unique_name: Mutex::new(None),
            objects: Mutex::new(HashMap::new()),
            pending_calls: Mutex::new(HashMap::new()),
            streams: Mutex::new(Vec::new()),
            next_stream_id: AtomicU64::new(1),
            disconnected: AtomicBool::new(false),
        });
        let guard = Arc::new(ConnectionGuard {
            shared: Arc::clone(&shared),
        });
        let weak_guard = Arc::downgrade(&guard);
        let (method_call_tx, method_call_rx) = mpsc::channel();

        let dispatch_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("tessera-dbus-dispatch".into())
            .spawn(move || dispatch_loop(dispatch_shared, weak_guard, method_call_rx))?;

        let reader_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("tessera-dbus-reader".into())
            .spawn(move || reader_loop(reader, reader_shared, method_call_tx))?;

        Ok(Self { guard })
    }

    fn shared(&self) -> &Arc<Shared> {
        &self.guard.shared
    }

    pub fn unique_name(&self) -> Option<String> {
        lock_or_recover(&self.shared().unique_name).clone()
    }

    /// Register an object handler at `path`.
    pub fn register_object(&self, path: impl Into<String>, handler: Arc<dyn ObjectHandler>) {
        lock_or_recover(&self.shared().objects).insert(path.into(), handler);
    }

    /// Request a well-known bus name (`org.freedesktop.DBus.RequestName`).
    pub fn request_name(&self, name: &str) -> Result<u32> {
        let reply = self.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "RequestName",
            &(name, 0u32),
        )?;
        Ok(FromArgs::from_args(reply.body)?)
    }

    /// Query whether a well-known bus name currently has an owner
    /// (`org.freedesktop.DBus.NameHasOwner`).
    pub fn name_has_owner(&self, name: &str) -> Result<bool> {
        let reply = self.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(name,),
        )?;
        Ok(FromArgs::from_args(reply.body)?)
    }

    /// Emit a D-Bus signal.
    pub fn emit_signal<B: ToArgs>(
        &self,
        destination: Option<&str>,
        path: &str,
        interface: &str,
        member: &str,
        body: &B,
    ) -> Result<()> {
        let shared = self.shared();
        if shared.disconnected.load(Ordering::Acquire) {
            return Err(Error::Disconnected);
        }
        let serial = shared.alloc_serial();
        let msg = Message::signal(serial, destination, path, interface, member, body.to_args())?;
        shared.send_message(&msg)
    }

    /// Call a D-Bus method synchronously and wait for its `MethodReturn` or `Error`.
    pub fn call_method<B: ToArgs>(
        &self,
        destination: Option<&str>,
        path: &str,
        interface: Option<&str>,
        member: &str,
        body: &B,
    ) -> Result<Message> {
        let shared = self.shared();
        let serial = shared.alloc_serial();
        let msg =
            Message::method_call(serial, destination, path, interface, member, body.to_args())?;
        let (tx, rx) = mpsc::channel();

        {
            let mut pending = lock_or_recover(&shared.pending_calls);
            if shared.disconnected.load(Ordering::Acquire) {
                return Err(Error::Disconnected);
            }
            pending.insert(serial, tx);
        }

        if let Err(err) = shared.send_message(&msg) {
            lock_or_recover(&shared.pending_calls).remove(&serial);
            return Err(err);
        }

        let incoming = rx.recv().map_err(|_| Error::Disconnected)??;
        match incoming.msg_type {
            MessageType::MethodReturn => Ok(incoming),
            MessageType::Error => {
                let name = incoming
                    .error_name
                    .unwrap_or_else(|| "org.freedesktop.DBus.Error.Failed".into());
                let detail = incoming
                    .body
                    .first()
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                Err(Error::MethodError { name, detail })
            }
            _ => Err(Error::Wire(WireError::InvalidFormat(
                "unexpected reply message type".into(),
            ))),
        }
    }
}

/// Ergonomic proxy bound to `(destination, path, interface)`.
#[derive(Clone)]
pub struct Proxy<'a> {
    conn: &'a Connection,
    destination: String,
    path: String,
    interface: String,
}

impl<'a> Proxy<'a> {
    pub fn new(
        conn: &'a Connection,
        destination: impl Into<String>,
        path: impl Into<String>,
        interface: impl Into<String>,
    ) -> Self {
        Self {
            conn,
            destination: destination.into(),
            path: path.into(),
            interface: interface.into(),
        }
    }

    pub fn call<B: ToArgs, R: FromArgs>(&self, method: &str, body: &B) -> Result<R> {
        let reply = self.conn.call_method(
            Some(&self.destination),
            &self.path,
            Some(&self.interface),
            method,
            body,
        )?;
        Ok(R::from_args(reply.body)?)
    }

    pub fn get_property<T: FromValue>(&self, name: &str) -> Result<T> {
        let reply = self.conn.call_method(
            Some(&self.destination),
            &self.path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(self.interface.as_str(), name),
        )?;
        let val: Value = FromArgs::from_args(reply.body)?;
        Ok(T::from_value(val)?)
    }

    pub fn set_property<T: ToValue>(&self, name: &str, value: T) -> Result<()> {
        let variant = Value::Variant(Box::new(value.to_value()));
        self.conn.call_method(
            Some(&self.destination),
            &self.path,
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &vec![
                Value::String(self.interface.clone()),
                Value::String(name.to_string()),
                variant,
            ],
        )?;
        Ok(())
    }

    pub fn get_all_properties(&self) -> Result<HashMap<String, Value>> {
        let reply = self.conn.call_method(
            Some(&self.destination),
            &self.path,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(self.interface.as_str(),),
        )?;
        Ok(FromArgs::from_args(reply.body)?)
    }
}

/// Synchronous signal stream filtered by interface/member/path.
pub struct MessageStream {
    conn: Connection,
    id: u64,
    rule: String,
    rx: Mutex<mpsc::Receiver<Message>>,
}

impl MessageStream {
    /// Subscribe using a D-Bus match rule and return a stream.
    ///
    /// The local subscription is registered before `AddMatch` returns so
    /// signals emitted immediately after `AddMatch` cannot be missed.
    pub fn for_match_rule(conn: &Connection, rule: &str) -> Result<Self> {
        let shared = conn.shared();
        let id = shared.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let filter = SignalFilter::from_match_rule(rule);
        let (tx, rx) = mpsc::channel();

        {
            let mut streams = lock_or_recover(&shared.streams);
            if shared.disconnected.load(Ordering::Acquire) {
                return Err(Error::Disconnected);
            }
            streams.push(SignalSubscription { id, filter, tx });
        }

        if let Err(err) = conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "AddMatch",
            &(rule,),
        ) {
            lock_or_recover(&shared.streams).retain(|sub| sub.id != id);
            return Err(err);
        }

        Ok(Self {
            conn: conn.clone(),
            id,
            rule: rule.to_string(),
            rx: Mutex::new(rx),
        })
    }

    /// Block until the next matching signal arrives (or connection closes).
    pub fn next(&self) -> Option<Message> {
        lock_or_recover(&self.rx).recv().ok()
    }
}

impl Drop for MessageStream {
    fn drop(&mut self) {
        let shared = self.conn.shared();
        lock_or_recover(&shared.streams).retain(|sub| sub.id != self.id);
        if !shared.disconnected.load(Ordering::Acquire) {
            let serial = shared.alloc_serial();
            if let Ok(mut msg) = Message::method_call(
                serial,
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "RemoveMatch",
                (self.rule.as_str(),).to_args(),
            ) {
                msg.flags |= FLAG_NO_REPLY_EXPECTED;
                let _ = shared.send_message(&msg);
            }
        }
    }
}

/// Convenience wrapper for `org.freedesktop.DBus` daemon calls.
pub mod fdo {
    use super::*;

    pub fn list_names(conn: &Connection) -> Result<Vec<String>> {
        let reply = conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )?;
        Ok(FromArgs::from_args(reply.body)?)
    }

    pub fn get_name_owner(conn: &Connection, name: &str) -> Result<String> {
        let reply = conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(name,),
        )?;
        Ok(FromArgs::from_args(reply.body)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pair() -> (Connection, TransportReader, TransportWriter) {
        let (client, server) = UnixStream::pair().expect("UnixStream::pair");
        let conn = Connection::from_authenticated_stream(client).expect("connection");
        let (srv_reader, srv_writer) = Transport::new(server).split().expect("split");
        (conn, srv_reader, srv_writer)
    }

    #[test]
    fn call_method_does_not_deadlock_while_signal_stream_is_blocked() {
        let (conn, mut srv_reader, mut srv_writer) = pair();

        let server = thread::spawn(move || {
            // 1. Answer AddMatch
            let add_match = srv_reader.read_message().expect("read AddMatch");
            assert_eq!(add_match.member.as_deref(), Some("AddMatch"));
            let reply = Message::method_return(1, add_match.serial, None, vec![]);
            srv_writer.send_message(&reply).expect("reply AddMatch");

            // 2. Answer SetWirelessEnabled while client signal thread is blocked
            let toggle = srv_reader.read_message().expect("read SetWirelessEnabled");
            assert_eq!(toggle.member.as_deref(), Some("SetWirelessEnabled"));
            let reply = Message::method_return(2, toggle.serial, None, vec![]);
            srv_writer
                .send_message(&reply)
                .expect("reply SetWirelessEnabled");

            // 3. Then emit the matching signal so the signal thread finishes
            let sig = Message::signal(
                3,
                None,
                "/com/hihusky/Kestrel",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                vec![],
            )
            .expect("signal");
            srv_writer.send_message(&sig).expect("send signal");
        });

        let stream = MessageStream::for_match_rule(
            &conn,
            "type='signal',interface='org.freedesktop.DBus.Properties'",
        )
        .expect("for_match_rule");

        let (sig_tx, sig_rx) = mpsc::channel();
        let signal_thread = thread::spawn(move || {
            let msg = stream.next();
            let _ = sig_tx.send(msg);
        });

        // Give the signal thread time to enter `stream.next()` before issuing a call.
        thread::sleep(Duration::from_millis(20));

        conn.call_method(
            Some("com.hihusky.Kestrel"),
            "/com/hihusky/Kestrel",
            Some("com.hihusky.Kestrel.Manager"),
            "SetWirelessEnabled",
            &(true,),
        )
        .expect("SetWirelessEnabled must not block on MessageStream::next");

        let received = sig_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("signal delivered")
            .expect("signal present");
        assert_eq!(received.member.as_deref(), Some("PropertiesChanged"));

        signal_thread.join().expect("signal thread");
        server.join().expect("server thread");
    }

    #[test]
    fn concurrent_calls_match_out_of_order_replies_by_serial() {
        let (conn, mut srv_reader, mut srv_writer) = pair();

        let server = thread::spawn(move || {
            let first = srv_reader.read_message().expect("read first");
            let second = srv_reader.read_message().expect("read second");

            // Reply out of order: second first, then first.
            let r2 = Message::method_return(
                10,
                second.serial,
                None,
                vec![Value::String(second.member.unwrap())],
            );
            let r1 = Message::method_return(
                11,
                first.serial,
                None,
                vec![Value::String(first.member.unwrap())],
            );
            srv_writer.send_message(&r2).expect("send r2");
            srv_writer.send_message(&r1).expect("send r1");
        });

        let c1 = conn.clone();
        let t1 = thread::spawn(move || {
            let reply = c1
                .call_method(Some("org.example"), "/a", Some("org.example"), "First", &())
                .expect("First");
            String::from_args(reply.body).expect("body")
        });
        let c2 = conn;
        let t2 = thread::spawn(move || {
            let reply = c2
                .call_method(
                    Some("org.example"),
                    "/b",
                    Some("org.example"),
                    "Second",
                    &(),
                )
                .expect("Second");
            String::from_args(reply.body).expect("body")
        });

        assert_eq!(t1.join().expect("t1"), "First");
        assert_eq!(t2.join().expect("t2"), "Second");
        server.join().expect("server");
    }

    #[test]
    fn object_handler_can_call_method_reentrantly_without_deadlocking() {
        struct ReentrantHandler;
        impl ObjectHandler for ReentrantHandler {
            fn handle_method_call(
                &self,
                conn: &Connection,
                _msg: &Message,
            ) -> std::result::Result<Vec<Value>, (String, String)> {
                let inner = conn
                    .call_method(
                        Some("org.example"),
                        "/peer",
                        Some("org.example"),
                        "Ping",
                        &(),
                    )
                    .map_err(|e| ("org.example.Error".to_string(), e.to_string()))?;
                Ok(inner.body)
            }
        }

        let (conn, mut srv_reader, mut srv_writer) = pair();
        conn.register_object("/agent", Arc::new(ReentrantHandler));

        let server = thread::spawn(move || {
            let call = Message::method_call(
                1,
                Some(":1.1"),
                "/agent",
                Some("org.example.Agent"),
                "RequestPassphrase",
                vec![],
            )
            .expect("call");
            srv_writer.send_message(&call).expect("send call");

            // Handler calls Ping back to us before replying.
            let ping = srv_reader.read_message().expect("read Ping");
            assert_eq!(ping.member.as_deref(), Some("Ping"));
            let pong =
                Message::method_return(2, ping.serial, None, vec![Value::String("ok".into())]);
            srv_writer.send_message(&pong).expect("send Pong");

            // Now we receive the original handler's reply.
            let reply = srv_reader.read_message().expect("read handler reply");
            assert_eq!(reply.reply_serial, Some(1));
            assert_eq!(String::from_args(reply.body).expect("body"), "ok");
        });

        server.join().expect("server");
        drop(conn);
    }

    #[test]
    fn peer_disconnect_wakes_pending_calls_and_signal_streams() {
        let (conn, mut srv_reader, mut srv_writer) = pair();

        let server = thread::spawn(move || {
            let add_match = srv_reader.read_message().expect("AddMatch");
            srv_writer
                .send_message(&Message::method_return(1, add_match.serial, None, vec![]))
                .expect("reply AddMatch");
            // Read the pending call, then drop the socket without replying.
            let _ = srv_reader.read_message();
            srv_writer.shutdown();
        });

        let stream = MessageStream::for_match_rule(&conn, "type='signal'").expect("stream");
        let sig_thread = thread::spawn(move || stream.next());

        let err = conn
            .call_method(Some("org.example"), "/", Some("org.example"), "Hang", &())
            .expect_err("must fail on disconnect");
        assert!(matches!(err, Error::Disconnected));
        assert!(sig_thread.join().expect("sig").is_none());
        server.join().expect("server");
    }
}
