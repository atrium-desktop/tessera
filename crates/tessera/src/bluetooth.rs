//! Client and supervisor for the out-of-process Bluetooth service (ADR-0339).
//!
//! The compositor never opens BlueZ or links `tessera-dbus`. It supervises one
//! sibling `tessera-bluetoothd` process, speaks its control protocol over a
//! per-user Unix socket, and publishes the service's backend-neutral
//! [`BluetoothSnapshot`] and [`BluetoothNotice`].
//!
//! Mirrors [`crate::network`] (`tessera-networkd`, ADR-0242) and completes
//! ADR-0207's D-Bus isolation invariant.

use std::net::Shutdown;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tessera_bluetooth::protocol::{self, Event, Request};
pub use tessera_bluetooth::{BackendKind, BluetoothNotice, BluetoothSnapshot};

/// How long the client waits before trying a missing service again.
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
/// Backoff after the daemon exits on its own.
const RESTART_BACKOFF: Duration = Duration::from_secs(2);
/// Bounded wait for a freshly spawned daemon to bind its socket.
const SPAWN_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const SPAWN_CONNECT_POLL: Duration = Duration::from_millis(25);
/// Grace period for `tessera-bluetoothd` to handle `Request::Shutdown` and
/// unlink its socket before falling back to `SIGKILL`.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
const BLUETOOTH_COMMAND_QUEUE_CAPACITY: usize = 64;

/// Which backend the compositor asks `tessera-bluetoothd` to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BluetoothServiceBackend {
    /// Production BlueZ provider; reports unavailable if absent.
    #[default]
    Auto,
    /// Deterministic preview/test backend. Never reachable in normal sessions.
    Mock,
}

impl BluetoothServiceBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Mock => "mock",
        }
    }
}

/// Options handed to `tessera-bluetoothd` on spawn.
#[derive(Debug, Clone, Default)]
pub struct BluetoothServiceOptions {
    pub backend: BluetoothServiceBackend,
}

#[derive(Default)]
struct Publication {
    snapshot: BluetoothSnapshot,
    notice: Option<BluetoothNotice>,
}

/// Non-blocking handle to the Bluetooth service.
#[derive(Clone)]
pub struct BluetoothHandle {
    commands: mpsc::SyncSender<Request>,
    publication: Arc<Mutex<Publication>>,
    revision: Arc<std::sync::atomic::AtomicU64>,
}

impl BluetoothHandle {
    /// Start the supervised `tessera-bluetoothd` service and its client thread.
    pub fn spawn_auto(options: BluetoothServiceOptions) -> Self {
        let socket = protocol::default_socket_path();
        let publication = Arc::new(Mutex::new(Publication {
            snapshot: BluetoothSnapshot::unavailable(
                BackendKind::Unavailable,
                "the bluetooth service is not reachable",
            ),
            notice: None,
        }));
        let revision = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let (commands, command_rx) = mpsc::sync_channel(BLUETOOTH_COMMAND_QUEUE_CAPACITY);
        let thread_publication = publication.clone();
        let thread_revision = revision.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("tessera-bluetooth".into())
            .spawn(move || {
                // Background bluetooth client: de-prioritized off the frame CPU.
                crate::runtime::sched::mark_background();
                run_client(
                    socket,
                    options,
                    thread_publication,
                    thread_revision,
                    command_rx,
                );
            })
        {
            log::error!("failed to spawn the bluetooth service client: {error}");
        }
        Self {
            commands,
            publication,
            revision,
        }
    }

    /// Monotonic revision bumped whenever the background client publishes a
    /// new snapshot or notice.
    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Try reading the latest snapshot without blocking the frame thread on
    /// the `nice +10` background worker (avoids priority inversion).
    pub fn try_snapshot(&self) -> Option<BluetoothSnapshot> {
        self.publication
            .try_lock()
            .ok()
            .map(|pub_state| pub_state.snapshot.clone())
    }

    /// Only the compositor consumes notices. Passive reads leave them intact.
    pub(crate) fn try_update(&self) -> Option<(BluetoothSnapshot, Option<BluetoothNotice>)> {
        let mut published = self.publication.try_lock().ok()?;
        Some((published.snapshot.clone(), published.notice.take()))
    }

    /// Read the latest snapshot during startup.
    pub fn snapshot(&self) -> BluetoothSnapshot {
        self.publication
            .lock()
            .map(|pub_state| pub_state.snapshot.clone())
            .unwrap_or_default()
    }

    pub fn set_enabled(&self, enabled: bool) {
        let _ = self.commands.try_send(Request::SetEnabled { enabled });
    }

    pub fn request_scan(&self) {
        let _ = self.commands.try_send(Request::Scan);
    }

    pub fn pair(&self, address: String) {
        let _ = self.commands.try_send(Request::Pair { address });
    }

    pub fn connect(&self, address: String) {
        let _ = self.commands.try_send(Request::Connect { address });
    }

    pub fn disconnect(&self, address: String) {
        let _ = self.commands.try_send(Request::Disconnect { address });
    }

    pub fn forget(&self, address: String) {
        let _ = self.commands.try_send(Request::Forget { address });
    }
}

fn run_client(
    socket: PathBuf,
    options: BluetoothServiceOptions,
    publication: Arc<Mutex<Publication>>,
    revision: Arc<std::sync::atomic::AtomicU64>,
    commands: Receiver<Request>,
) {
    let mut child: Option<Child> = None;
    let mut next_spawn = Instant::now();
    loop {
        if child
            .as_mut()
            .and_then(|child| child.try_wait().ok())
            .flatten()
            .is_some()
        {
            child = None;
            next_spawn = Instant::now() + RESTART_BACKOFF;
        }

        if !socket_parent_is_private(&socket) {
            discard_commands(&commands, &publication, &revision);
            set_unavailable(
                &publication,
                &revision,
                "the bluetooth service socket directory is not private",
            );
            std::thread::sleep(RECONNECT_DELAY);
            continue;
        }

        // Connect before spawning: reuse an already-running per-user daemon if
        // another VT's compositor owns it.
        let stream = match UnixStream::connect(&socket) {
            Ok(stream) => stream,
            Err(_) => {
                let mut just_spawned = false;
                if child.is_none() && Instant::now() >= next_spawn {
                    child = spawn_daemon(&socket, &options);
                    if child.is_some() {
                        just_spawned = true;
                    } else {
                        next_spawn = Instant::now() + RESTART_BACKOFF;
                    }
                }
                let connected = if just_spawned {
                    connect_after_spawn(&socket, &mut child)
                } else {
                    UnixStream::connect(&socket).ok()
                };
                match connected {
                    Some(stream) => stream,
                    None => {
                        discard_commands(&commands, &publication, &revision);
                        set_unavailable(
                            &publication,
                            &revision,
                            "the bluetooth service is not reachable",
                        );
                        std::thread::sleep(RECONNECT_DELAY);
                        continue;
                    }
                }
            }
        };

        let Ok(mut writer) = stream.try_clone() else {
            discard_commands(&commands, &publication, &revision);
            std::thread::sleep(RECONNECT_DELAY);
            continue;
        };
        let Ok(shutdown_handle) = stream.try_clone() else {
            discard_commands(&commands, &publication, &revision);
            std::thread::sleep(RECONNECT_DELAY);
            continue;
        };
        let (events_tx, events_rx) = mpsc::channel();
        let mut reader = stream;
        let reader_thread = match std::thread::Builder::new()
            .name("tessera-bluetooth-reader".into())
            .spawn(move || {
                crate::runtime::sched::mark_background();
                while let Ok(Some(event)) = protocol::read_frame::<_, Event>(&mut reader) {
                    if events_tx.send(event).is_err() {
                        break;
                    }
                }
            }) {
            Ok(handle) => handle,
            Err(error) => {
                log::warn!("bluetooth service: could not start the event reader: {error}");
                discard_commands(&commands, &publication, &revision);
                let _ = shutdown_handle.shutdown(Shutdown::Both);
                std::thread::sleep(RECONNECT_DELAY);
                continue;
            }
        };

        let _ = protocol::write_frame(
            &mut writer,
            &Request::Hello {
                version: protocol::PROTOCOL_VERSION,
            },
        );
        let _ = protocol::write_frame(&mut writer, &Request::Subscribe);

        let mut connection_error = "the bluetooth service is not reachable".to_string();
        loop {
            match events_rx.try_recv() {
                Ok(Event::HelloAck { version, .. }) if version != protocol::PROTOCOL_VERSION => {
                    connection_error = format!(
                        "the bluetooth service speaks protocol version {version}; \
                         this client speaks {}",
                        protocol::PROTOCOL_VERSION
                    );
                    break;
                }
                Ok(event) => apply_event(&publication, &revision, event),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => break,
            }

            match commands.recv_timeout(Duration::from_millis(100)) {
                Ok(request) => {
                    if protocol::write_frame(&mut writer, &request).is_err() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = protocol::write_frame(&mut writer, &Request::Shutdown);
                    let _ = shutdown_handle.shutdown(Shutdown::Both);
                    let _ = reader_thread.join();
                    if let Some(child) = child.take() {
                        stop_child_gracefully(child);
                    }
                    return;
                }
            }
        }

        let _ = shutdown_handle.shutdown(Shutdown::Both);
        let _ = reader_thread.join();
        // Drop commands queued while disconnected so stale pair/connect/power
        // actions are never replayed after a service restart, and surface a
        // failure notice for any dropped user action.
        discard_commands(&commands, &publication, &revision);
        set_unavailable(&publication, &revision, &connection_error);
        std::thread::sleep(RECONNECT_DELAY);
    }
}

fn connect_after_spawn(socket: &Path, child: &mut Option<Child>) -> Option<UnixStream> {
    let deadline = Instant::now() + SPAWN_CONNECT_TIMEOUT;
    loop {
        if let Ok(stream) = UnixStream::connect(socket) {
            return Some(stream);
        }
        if child
            .as_mut()
            .and_then(|c| c.try_wait().ok())
            .flatten()
            .is_some()
        {
            *child = None;
            return None;
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(SPAWN_CONNECT_POLL);
    }
}

fn stop_child_gracefully(mut child: Child) {
    let deadline = Instant::now() + SHUTDOWN_GRACE;
    loop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(SPAWN_CONNECT_POLL);
    }
}

fn discard_commands(
    commands: &Receiver<Request>,
    publication: &Arc<Mutex<Publication>>,
    revision: &std::sync::atomic::AtomicU64,
) {
    let mut dropped_user_action = false;
    while let Ok(req) = commands.try_recv() {
        if !matches!(
            req,
            Request::Hello { .. } | Request::Subscribe | Request::Shutdown
        ) {
            dropped_user_action = true;
        }
    }
    if dropped_user_action {
        let mut published = publication
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        published.notice = Some(BluetoothNotice::Failed);
        revision.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
}

fn socket_parent_is_private(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(metadata) = std::fs::symlink_metadata(parent) else {
        return false;
    };
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let own_uid = unsafe { libc::getuid() };
    metadata.file_type().is_dir()
        && metadata.uid() == own_uid
        && metadata.permissions().mode() & 0o022 == 0
}

fn set_unavailable(
    publication: &Arc<Mutex<Publication>>,
    revision: &std::sync::atomic::AtomicU64,
    reason: &str,
) {
    let mut published = publication
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let next = BluetoothSnapshot::unavailable(BackendKind::Unavailable, reason);
    if published.snapshot != next {
        published.snapshot = next;
        revision.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
}

fn spawn_daemon(socket: &Path, options: &BluetoothServiceOptions) -> Option<Child> {
    let program = crate::runtime::trusted_sibling_program("tessera-bluetoothd").ok()?;
    Command::new(program)
        .arg("--socket")
        .arg(socket)
        .arg("--backend")
        .arg(options.backend.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .ok()
}

fn apply_event(
    publication: &Arc<Mutex<Publication>>,
    revision: &std::sync::atomic::AtomicU64,
    event: Event,
) {
    let mut published = publication
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut changed = false;
    match event {
        Event::Status { status } => {
            if published.snapshot != status {
                published.snapshot = status;
                changed = true;
            }
        }
        Event::Notice { notice } => {
            published.notice = Some(notice);
            changed = true;
        }
        Event::HelloAck { .. } => {}
        Event::Error { message } => {
            log::warn!("bluetooth service: {message}");
            published.snapshot.last_error = Some(message);
            changed = true;
        }
    }
    if changed {
        revision.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::system::{BluetoothDevice, BluetoothKind, BluetoothLinkState};

    #[test]
    fn a_status_event_replaces_the_whole_snapshot() {
        let publication = Arc::new(Mutex::new(Publication {
            snapshot: BluetoothSnapshot::unavailable(BackendKind::Unavailable, "not reachable"),
            notice: None,
        }));
        let revision = std::sync::atomic::AtomicU64::new(1);
        apply_event(
            &publication,
            &revision,
            Event::Status {
                status: BluetoothSnapshot {
                    available: true,
                    backend: BackendKind::Bluez,
                    enabled: Some(true),
                    state: BluetoothLinkState::Connected,
                    devices: vec![BluetoothDevice {
                        address: "AA:BB:CC:DD:EE:01".to_owned(),
                        name: "Headphones".to_owned(),
                        kind: BluetoothKind::Audio,
                        connected: true,
                        paired: true,
                        trusted: true,
                    }],
                    last_error: None,
                },
            },
        );
        assert_eq!(revision.load(std::sync::atomic::Ordering::Acquire), 2);
        let snap = publication.lock().expect("publication").snapshot.clone();
        assert!(snap.available);
        assert_eq!(snap.backend, BackendKind::Bluez);
        assert_eq!(
            snap.connected_device().map(|d| d.name.as_str()),
            Some("Headphones")
        );
    }

    #[test]
    fn notice_and_error_events_bump_revision_without_faking_availability() {
        let publication = Arc::new(Mutex::new(Publication {
            snapshot: BluetoothSnapshot::unavailable(BackendKind::Unavailable, "not reachable"),
            notice: None,
        }));
        let revision = std::sync::atomic::AtomicU64::new(1);
        apply_event(
            &publication,
            &revision,
            Event::Notice {
                notice: BluetoothNotice::Failed,
            },
        );
        assert_eq!(revision.load(std::sync::atomic::Ordering::Acquire), 2);
        let state = publication.lock().expect("publication");
        assert!(!state.snapshot.available);
        assert_eq!(state.notice, Some(BluetoothNotice::Failed));
    }

    #[test]
    fn a_shared_socket_directory_is_not_trusted() {
        let directory = tempfile::tempdir().expect("tempdir");
        assert!(socket_parent_is_private(
            &directory.path().join("tessera-bluetoothd.sock")
        ));
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o777))
            .expect("chmod");
        assert!(!socket_parent_is_private(
            &directory.path().join("tessera-bluetoothd.sock")
        ));
    }

    #[test]
    fn commands_queued_while_disconnected_are_discarded_and_emit_failed_notice() {
        let (sender, receiver) = mpsc::channel();
        let publication = Arc::new(Mutex::new(Publication::default()));
        let revision = std::sync::atomic::AtomicU64::new(1);
        sender.send(Request::Scan).expect("scan");
        sender
            .send(Request::SetEnabled { enabled: false })
            .expect("power");
        discard_commands(&receiver, &publication, &revision);
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(revision.load(std::sync::atomic::Ordering::Acquire), 2);
        assert_eq!(
            publication.lock().expect("publication").notice,
            Some(BluetoothNotice::Failed)
        );
    }

    #[test]
    fn client_loop_round_trips_over_real_unix_socket() {
        use std::os::unix::net::UnixListener;

        let directory = tempfile::tempdir().expect("tempdir");
        let socket = directory.path().join("tessera-bluetoothd.sock");
        let listener = UnixListener::bind(&socket).expect("bind");

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let hello: Option<Request> = protocol::read_frame(&mut stream).expect("hello");
            assert_eq!(
                hello,
                Some(Request::Hello {
                    version: protocol::PROTOCOL_VERSION
                })
            );
            let sub: Option<Request> = protocol::read_frame(&mut stream).expect("subscribe");
            assert_eq!(sub, Some(Request::Subscribe));
            protocol::write_frame(
                &mut stream,
                &Event::HelloAck {
                    version: protocol::PROTOCOL_VERSION,
                    backend: BackendKind::Mock,
                    available: true,
                },
            )
            .expect("ack");
            protocol::write_frame(
                &mut stream,
                &Event::Status {
                    status: BluetoothSnapshot {
                        available: true,
                        backend: BackendKind::Mock,
                        enabled: Some(true),
                        state: BluetoothLinkState::Idle,
                        devices: Vec::new(),
                        last_error: None,
                    },
                },
            )
            .expect("status");

            let cmd: Option<Request> = protocol::read_frame(&mut stream).expect("cmd");
            assert_eq!(cmd, Some(Request::SetEnabled { enabled: false }));
            protocol::write_frame(
                &mut stream,
                &Event::Notice {
                    notice: BluetoothNotice::Power { enabled: false },
                },
            )
            .expect("notice");

            let shutdown: Option<Request> = protocol::read_frame(&mut stream).expect("shutdown");
            assert_eq!(shutdown, Some(Request::Shutdown));
        });

        let publication = Arc::new(Mutex::new(Publication::default()));
        let revision = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let (tx, rx) = mpsc::sync_channel(8);
        let client_pub = publication.clone();
        let client_rev = revision.clone();
        let client = std::thread::spawn(move || {
            run_client(
                socket,
                BluetoothServiceOptions::default(),
                client_pub,
                client_rev,
                rx,
            );
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        while !publication.lock().expect("pub").snapshot.available {
            assert!(Instant::now() < deadline, "timed out waiting for snapshot");
            std::thread::sleep(Duration::from_millis(20));
        }

        tx.send(Request::SetEnabled { enabled: false })
            .expect("send");
        let deadline = Instant::now() + Duration::from_secs(3);
        while publication.lock().expect("pub").notice
            != Some(BluetoothNotice::Power { enabled: false })
        {
            assert!(Instant::now() < deadline, "timed out waiting for notice");
            std::thread::sleep(Duration::from_millis(20));
        }

        drop(tx);
        client.join().expect("client join");
        server.join().expect("server join");
        assert!(revision.load(std::sync::atomic::Ordering::Acquire) >= 3);
    }
}
