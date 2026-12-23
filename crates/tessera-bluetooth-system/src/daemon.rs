//! The out-of-process Bluetooth service (`tessera-bluetoothd`, ADR-0339).
//!
//! One long-lived process owns the system D-Bus connection to BlueZ, a backend,
//! and a neutral [`BluetoothSnapshot`]. The compositor connects to a per-user
//! Unix socket, subscribes, and sends verbs. The wire format is the 4-byte
//! big-endian length + JSON framing in [`tessera_bluetooth::protocol`].
//!
//! Shutdown is bounded (ADR-0281): the socket is unlinked first, the worker is
//! asked to stop via `Request::Shutdown`, and the join is bounded well inside
//! the systemd unit's `TimeoutStopSec`.

use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tessera_bluetooth::protocol::{Event, PROTOCOL_VERSION, Request, read_frame, write_frame};
use tessera_bluetooth::{
    BackendKind, BluetoothBackend, BluetoothNotice, BluetoothSnapshot, UnavailableBluetoothBackend,
};
use tessera_desktop::system::BluetoothLinkState;

use crate::selection::{DaemonBackend, open_backend};

const IDLE_CADENCE: Duration = Duration::from_millis(500);
const INITIAL_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(60);
const ACCEPT_POLL: Duration = Duration::from_millis(50);
/// Bounded wait for the worker after signalling stop (ADR-0281).
const SHUTDOWN_JOIN: Duration = Duration::from_secs(2);
const JOIN_POLL: Duration = Duration::from_millis(10);

/// Service configuration.
#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub socket: PathBuf,
    pub backend: DaemonBackend,
}

impl Default for DaemonOptions {
    fn default() -> Self {
        Self {
            socket: tessera_bluetooth::protocol::default_socket_path(),
            backend: DaemonBackend::Auto,
        }
    }
}

struct DaemonState {
    status: BluetoothSnapshot,
    next_subscriber_id: u64,
    subscribers: Vec<(u64, Sender<Event>)>,
}

type BackendOpener = Box<dyn FnMut() -> Box<dyn BluetoothBackend> + Send>;

/// Run the service until signalled or a client sends `Shutdown`.
pub fn run(options: DaemonOptions) -> Result<(), String> {
    let shutdown = Arc::new(AtomicBool::new(false));
    tessera_env::signals::install_shutdown_flag_into(&shutdown)
        .map_err(|error| format!("could not install signal handlers: {error}"))?;
    run_until(options, shutdown)
}

fn run_until(options: DaemonOptions, shutdown: Arc<AtomicBool>) -> Result<(), String> {
    let choice = options.backend;
    run_with_opener(options, shutdown, Box::new(move || open_backend(choice)))
}

fn run_with_opener(
    options: DaemonOptions,
    shutdown: Arc<AtomicBool>,
    mut opener: BackendOpener,
) -> Result<(), String> {
    let listener = bind_socket(&options.socket)
        .map_err(|error| format!("could not bind {}: {error}", options.socket.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("could not configure {}: {error}", options.socket.display()))?;

    let backend = opener();
    let initial = backend.snapshot();
    if !initial.available {
        log::info!(
            "bluetooth service: unavailable: {}",
            initial
                .last_error
                .as_deref()
                .unwrap_or("no bluetooth service is available")
        );
    }
    let state = Arc::new(Mutex::new(DaemonState {
        status: initial,
        next_subscriber_id: 1,
        subscribers: Vec::new(),
    }));
    let (commands, worker) = spawn_worker(backend, opener, state.clone())
        .map_err(|error| format!("could not start the bluetooth worker: {error}"))?;

    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let state = state.clone();
                let commands = commands.clone();
                let shutdown = shutdown.clone();
                thread::Builder::new()
                    .name("tessera-bluetooth-client".into())
                    .spawn(move || handle_client(stream, state, commands, shutdown))
                    .ok();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            Err(error) => {
                log::warn!("bluetooth service: accept failed: {error}");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }

    // Stop accepting first so no client can reconnect into a half-stopped daemon.
    let _ = std::fs::remove_file(&options.socket);
    // Ask the worker to stop explicitly rather than relying on channel closure
    // (ADR-0281).
    let _ = commands.send(Request::Shutdown);
    if !join_within(worker, SHUTDOWN_JOIN) {
        log::warn!(
            "bluetooth service: worker did not stop within {SHUTDOWN_JOIN:?} \
             (a backend call is still in flight); exiting without it"
        );
    }
    Ok(())
}

fn join_within(worker: thread::JoinHandle<()>, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    while !worker.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(JOIN_POLL);
    }
    let _ = worker.join();
    true
}

fn spawn_worker(
    mut backend: Box<dyn BluetoothBackend>,
    mut opener: BackendOpener,
    state: Arc<Mutex<DaemonState>>,
) -> io::Result<(Sender<Request>, thread::JoinHandle<()>)> {
    let (commands, receiver) = mpsc::channel::<Request>();
    let handle = thread::Builder::new()
        .name("tessera-bluetooth".into())
        .spawn(move || {
            let mut retry = INITIAL_RETRY;
            let mut next_probe =
                (backend.kind() == BackendKind::Unavailable).then(|| Instant::now() + retry);
            let mut last_published = backend.snapshot();
            loop {
                let request = match receiver.recv_timeout(IDLE_CADENCE) {
                    Ok(Request::Shutdown) => break,
                    Ok(request) => Some(request),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };

                // Reopen when unavailable: immediately on an incoming command,
                // or on the exponential backoff schedule (5 s -> 60 s).
                if backend.kind() == BackendKind::Unavailable
                    && (request.is_some()
                        || next_probe.is_none_or(|deadline| Instant::now() >= deadline))
                {
                    let candidate = opener();
                    if candidate.kind() != BackendKind::Unavailable {
                        log::info!("bluetooth service: backend ready");
                        backend = candidate;
                        retry = INITIAL_RETRY;
                        next_probe = None;
                    } else {
                        backend = candidate;
                        next_probe = Some(Instant::now() + retry);
                        retry = (retry * 2).min(MAX_RETRY);
                    }
                }

                if let Some(cmd) = request {
                    match apply(&*backend, &cmd) {
                        Ok(()) => {
                            if let Request::SetEnabled { enabled } = cmd {
                                broadcast_notice(&state, BluetoothNotice::Power { enabled });
                            }
                        }
                        Err(error) => {
                            broadcast_error(&state, error);
                            broadcast_notice(&state, BluetoothNotice::Failed);
                        }
                    }
                }

                backend.poll();
                if backend.kind() != BackendKind::Unavailable
                    && backend.state() == BluetoothLinkState::Unavailable
                {
                    backend = Box::new(UnavailableBluetoothBackend::new("bluetooth provider lost"));
                    next_probe = Some(Instant::now() + retry);
                    retry = (retry * 2).min(MAX_RETRY);
                }

                let next = backend.snapshot();
                if next != last_published {
                    last_published = next.clone();
                    publish(&state, next);
                }
            }
            publish(&state, backend.snapshot());
        })?;
    Ok((commands, handle))
}

fn apply(backend: &dyn BluetoothBackend, request: &Request) -> Result<(), String> {
    match request {
        Request::SetEnabled { enabled } => backend.set_enabled(*enabled),
        Request::Scan => backend.scan(),
        Request::Pair { address } => backend.pair(address),
        Request::Connect { address } => backend.connect(address),
        Request::Disconnect { address } => backend.disconnect(address),
        Request::Forget { address } => backend.forget(address),
        Request::Hello { .. } | Request::Subscribe | Request::Shutdown => Ok(()),
    }
}

fn publish(state: &Arc<Mutex<DaemonState>>, status: BluetoothSnapshot) {
    let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
    state.status = status.clone();
    state.subscribers.retain(|(_, subscriber)| {
        subscriber
            .send(Event::Status {
                status: status.clone(),
            })
            .is_ok()
    });
}

fn broadcast_notice(state: &Arc<Mutex<DaemonState>>, notice: BluetoothNotice) {
    let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
    state
        .subscribers
        .retain(|(_, subscriber)| subscriber.send(Event::Notice { notice }).is_ok());
}

fn broadcast_error(state: &Arc<Mutex<DaemonState>>, message: String) {
    log::warn!("bluetooth service command failed: {message}");
    let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
    state.subscribers.retain(|(_, subscriber)| {
        subscriber
            .send(Event::Error {
                message: message.clone(),
            })
            .is_ok()
    });
}

fn handle_client(
    stream: UnixStream,
    state: Arc<Mutex<DaemonState>>,
    commands: Sender<Request>,
    shutdown: Arc<AtomicBool>,
) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let (events, receiver) = mpsc::channel::<Event>();
    let writer_thread = thread::Builder::new()
        .name("tessera-bluetooth-writer".into())
        .spawn(move || {
            for event in receiver {
                if write_frame(&mut writer, &event).is_err() {
                    break;
                }
            }
        })
        .ok();

    let mut reader = stream;
    let mut negotiated = false;
    let mut subscriber_id: Option<u64> = None;
    while let Ok(Some(request)) = read_frame::<_, Request>(&mut reader) {
        match request {
            Request::Hello { version } => {
                let (backend, available) = {
                    let state = state.lock().unwrap_or_else(|error| error.into_inner());
                    (state.status.backend, state.status.available)
                };
                let _ = events.send(Event::HelloAck {
                    version: PROTOCOL_VERSION,
                    backend,
                    available,
                });
                negotiated = version == PROTOCOL_VERSION;
                if !negotiated {
                    let _ = events.send(Event::Error {
                        message: format!(
                            "protocol version {version} does not match this service ({PROTOCOL_VERSION})"
                        ),
                    });
                    break;
                }
            }
            Request::Subscribe => {
                if !negotiated {
                    let _ = events.send(Event::Error {
                        message: "the bluetooth service requires a matching Hello first"
                            .to_string(),
                    });
                    break;
                }
                let status = {
                    let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
                    let status = state.status.clone();
                    if subscriber_id.is_none() {
                        let id = state.next_subscriber_id;
                        state.next_subscriber_id = state.next_subscriber_id.wrapping_add(1);
                        state.subscribers.push((id, events.clone()));
                        subscriber_id = Some(id);
                    }
                    status
                };
                let _ = events.send(Event::Status { status });
            }
            Request::Shutdown => {
                shutdown.store(true, Ordering::Relaxed);
                let _ = commands.send(Request::Shutdown);
                break;
            }
            other => {
                if !negotiated {
                    let _ = events.send(Event::Error {
                        message: "the bluetooth service requires a matching Hello first"
                            .to_string(),
                    });
                    break;
                }
                if commands.send(other).is_err() {
                    break;
                }
            }
        }
    }

    if let Some(id) = subscriber_id {
        let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
        state.subscribers.retain(|(existing, _)| *existing != id);
    }
    drop(events);
    if let Some(handle) = writer_thread {
        let _ = handle.join();
    }
}

fn bind_socket(path: &Path) -> io::Result<UnixListener> {
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        let metadata = std::fs::symlink_metadata(parent)?;
        // SAFETY: `getuid` has no preconditions and cannot fail.
        let own_uid = unsafe { libc::getuid() };
        if !metadata.file_type().is_dir()
            || metadata.uid() != own_uid
            || metadata.permissions().mode() & 0o022 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "refusing a bluetooth socket in {}: parent must be an owner-only directory",
                    parent.display()
                ),
            ));
        }
    }
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if !metadata.file_type().is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("refusing to replace non-socket {}", path.display()),
            ));
        }
        if UnixStream::connect(path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!(
                    "another bluetooth service is listening on {}",
                    path.display()
                ),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tessera_bluetooth::MockBluetoothBackend;

    fn connect_with_retry(path: &Path) -> UnixStream {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match UnixStream::connect(path) {
                Ok(stream) => return stream,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Err(error) => panic!("could not connect to {}: {error}", path.display()),
            }
        }
    }

    #[test]
    fn a_non_socket_at_the_path_is_never_replaced() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("tessera-bluetoothd.sock");
        std::fs::write(&path, b"not a socket").expect("write");
        let error = bind_socket(&path).expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_shared_socket_directory_is_refused() {
        let directory = tempfile::tempdir().expect("tempdir");
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o777))
            .expect("chmod");
        let path = directory.path().join("tessera-bluetoothd.sock");
        let error = bind_socket(&path).expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn daemon_round_trip_mock_lifecycle_and_clean_shutdown() {
        let directory = tempfile::tempdir().expect("tempdir");
        let socket = directory.path().join("tessera-bluetoothd.sock");
        let shutdown = Arc::new(AtomicBool::new(false));
        let daemon_socket = socket.clone();
        let daemon = thread::spawn(move || {
            run_until(
                DaemonOptions {
                    socket: daemon_socket,
                    backend: DaemonBackend::Mock,
                },
                shutdown,
            )
            .expect("daemon run");
        });

        let mut stream = connect_with_retry(&socket);
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        write_frame(
            &mut stream,
            &Request::Hello {
                version: PROTOCOL_VERSION,
            },
        )
        .expect("hello");
        write_frame(&mut stream, &Request::Subscribe).expect("subscribe");

        let ack: Option<Event> = read_frame(&mut stream).expect("ack");
        assert!(matches!(
            ack,
            Some(Event::HelloAck {
                version: PROTOCOL_VERSION,
                backend: BackendKind::Mock,
                available: true
            })
        ));
        let initial: Option<Event> = read_frame(&mut stream).expect("initial status");
        assert!(matches!(
            initial,
            Some(Event::Status { status }) if status.available && status.backend == BackendKind::Mock
        ));

        // Power off -> Notice::Power { enabled: false } + Status { Disabled }
        write_frame(&mut stream, &Request::SetEnabled { enabled: false }).expect("power off");
        let mut saw_notice = false;
        let mut saw_disabled = false;
        while !(saw_notice && saw_disabled) {
            match read_frame::<_, Event>(&mut stream).expect("event") {
                Some(Event::Notice {
                    notice: BluetoothNotice::Power { enabled: false },
                }) => saw_notice = true,
                Some(Event::Status { status })
                    if status.enabled == Some(false)
                        && status.state == BluetoothLinkState::Disabled =>
                {
                    saw_disabled = true
                }
                Some(_) => {}
                None => panic!("unexpected EOF"),
            }
        }

        // Shutdown cleanly unlinks the socket and joins the daemon.
        write_frame(&mut stream, &Request::Shutdown).expect("shutdown");
        daemon.join().expect("daemon join");
        assert!(!socket.exists());
    }

    #[test]
    fn worker_reopens_on_demand_after_initial_failure() {
        let directory = tempfile::tempdir().expect("tempdir");
        let socket = directory.path().join("tessera-bluetoothd.sock");
        let shutdown = Arc::new(AtomicBool::new(false));
        let attempts = Arc::new(AtomicUsize::new(0));
        let daemon_socket = socket.clone();
        let daemon_shutdown = shutdown.clone();
        let daemon = thread::spawn(move || {
            run_with_opener(
                DaemonOptions {
                    socket: daemon_socket,
                    backend: DaemonBackend::Auto,
                },
                daemon_shutdown,
                Box::new(move || {
                    if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        Box::new(UnavailableBluetoothBackend::new("temporarily unavailable"))
                    } else {
                        Box::new(MockBluetoothBackend::new())
                    }
                }),
            )
            .expect("daemon run");
        });

        let mut stream = connect_with_retry(&socket);
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        write_frame(
            &mut stream,
            &Request::Hello {
                version: PROTOCOL_VERSION,
            },
        )
        .expect("hello");
        write_frame(&mut stream, &Request::Subscribe).expect("subscribe");
        let _: Option<Event> = read_frame(&mut stream).expect("ack");
        let initial: Option<Event> = read_frame(&mut stream).expect("initial");
        assert!(matches!(initial, Some(Event::Status { status }) if !status.available));

        // Sending a command triggers immediate reopen.
        write_frame(&mut stream, &Request::SetEnabled { enabled: false }).expect("power off");
        let mut saw_notice = false;
        let mut saw_disabled = false;
        while !(saw_notice && saw_disabled) {
            match read_frame::<_, Event>(&mut stream).expect("event") {
                Some(Event::Notice {
                    notice: BluetoothNotice::Power { enabled: false },
                }) => saw_notice = true,
                Some(Event::Status { status }) if status.enabled == Some(false) => {
                    saw_disabled = true
                }
                Some(_) => {}
                None => panic!("unexpected EOF"),
            }
        }

        shutdown.store(true, Ordering::Relaxed);
        daemon.join().expect("daemon join");
    }

    #[test]
    fn live_socket_returns_addr_in_use_and_stale_socket_is_replaced() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("tessera-bluetoothd.sock");
        let live = bind_socket(&path).expect("initial bind");
        let err = bind_socket(&path).expect_err("live socket must fail");
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        drop(live);
        // Socket file remains on disk as a stale entry; rebinding must replace it.
        assert!(path.exists());
        let rebound = bind_socket(&path).expect("stale socket replaced");
        drop(rebound);
    }

    #[test]
    fn protocol_version_mismatch_and_unnegotiated_commands_are_rejected() {
        let directory = tempfile::tempdir().expect("tempdir");
        let socket = directory.path().join("tessera-bluetoothd.sock");
        let shutdown = Arc::new(AtomicBool::new(false));
        let daemon_socket = socket.clone();
        let daemon_shutdown = shutdown.clone();
        let daemon = thread::spawn(move || {
            run_until(
                DaemonOptions {
                    socket: daemon_socket,
                    backend: DaemonBackend::Mock,
                },
                daemon_shutdown,
            )
            .expect("daemon run");
        });

        // 1. Wrong version -> HelloAck + Error + clean EOF.
        let mut wrong = connect_with_retry(&socket);
        wrong
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        write_frame(&mut wrong, &Request::Hello { version: 999 }).expect("hello");
        let ack: Option<Event> = read_frame(&mut wrong).expect("ack");
        assert!(matches!(
            ack,
            Some(Event::HelloAck {
                version: PROTOCOL_VERSION,
                ..
            })
        ));
        let err: Option<Event> = read_frame(&mut wrong).expect("err");
        assert!(matches!(err, Some(Event::Error { .. })));
        assert_eq!(read_frame::<_, Event>(&mut wrong).expect("eof"), None);

        // 2. Unnegotiated Subscribe -> Error + clean EOF.
        let mut unneg = connect_with_retry(&socket);
        unneg
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        write_frame(&mut unneg, &Request::Subscribe).expect("subscribe");
        let err: Option<Event> = read_frame(&mut unneg).expect("err");
        assert!(matches!(err, Some(Event::Error { .. })));
        assert_eq!(read_frame::<_, Event>(&mut unneg).expect("eof"), None);

        shutdown.store(true, Ordering::Relaxed);
        daemon.join().expect("daemon join");
    }

    #[test]
    fn bounded_shutdown_exits_within_budget_even_when_worker_is_blocked() {
        struct BlockingBackend(Arc<AtomicBool>);
        impl BluetoothBackend for BlockingBackend {
            fn kind(&self) -> BackendKind {
                BackendKind::Mock
            }
            fn set_enabled(&self, _: bool) -> Result<(), String> {
                Ok(())
            }
            fn scan(&self) -> Result<(), String> {
                while !self.0.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(20));
                }
                Ok(())
            }
            fn pair(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn connect(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn disconnect(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn forget(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn poll(&self) {}
            fn enabled(&self) -> Option<bool> {
                Some(true)
            }
            fn state(&self) -> BluetoothLinkState {
                BluetoothLinkState::Idle
            }
            fn devices(&self) -> Vec<tessera_desktop::system::BluetoothDevice> {
                Vec::new()
            }
        }

        let directory = tempfile::tempdir().expect("tempdir");
        let socket = directory.path().join("tessera-bluetoothd.sock");
        let shutdown = Arc::new(AtomicBool::new(false));
        let release_worker = Arc::new(AtomicBool::new(false));
        let worker_flag = release_worker.clone();
        let daemon_socket = socket.clone();
        let daemon_shutdown = shutdown.clone();
        let daemon = thread::spawn(move || {
            run_with_opener(
                DaemonOptions {
                    socket: daemon_socket,
                    backend: DaemonBackend::Auto,
                },
                daemon_shutdown,
                Box::new(move || Box::new(BlockingBackend(worker_flag.clone()))),
            )
            .expect("daemon run");
        });

        let mut client = connect_with_retry(&socket);
        write_frame(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
            },
        )
        .expect("hello");
        write_frame(&mut client, &Request::Subscribe).expect("subscribe");
        write_frame(&mut client, &Request::Scan).expect("park worker");
        thread::sleep(Duration::from_millis(50));

        // Signal stop while client stays connected and worker is parked.
        let started = Instant::now();
        shutdown.store(true, Ordering::Relaxed);
        daemon.join().expect("bounded daemon join");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(4),
            "daemon took {elapsed:?} to stop (exceeded bounded ADR-0281 window)"
        );
        assert!(!socket.exists());
        // Let the parked background thread unwind cleanly before test exit.
        release_worker.store(true, Ordering::Relaxed);
    }
}
