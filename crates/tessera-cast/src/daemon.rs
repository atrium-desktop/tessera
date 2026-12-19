//! The out-of-process cast service (ADR-0188, ADR-0192).
//!
//! One long-lived process owns discovery and sessions. The compositor connects
//! to a per-user Unix socket, sends commands, and renders the `CastStatus`
//! snapshots this service pushes. Nothing here is inferred by chrome, and no
//! command kills a process by name: a session stops through its own flag.
//!
//! The wire format is a 4-byte big-endian length followed by a JSON body. It is
//! versioned in [`PROTOCOL_VERSION`] and carries only `tessera-desktop`'s
//! backend-neutral vocabulary.

use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tessera_desktop::system::{
    CastCapability, CastDiscovery, CastProtocol, CastServiceState, CastSession, CastSessionState,
    CastSink, CastStatus,
};

use crate::session::{self, MediaSource, Radio, SessionEvent, SessionOptions};

/// Bumped whenever [`Request`] or [`Event`] changes shape.
pub const PROTOCOL_VERSION: u32 = 2;

/// A command from a client.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Request {
    Hello {
        version: u32,
    },
    Subscribe,
    StartDiscovery,
    StopDiscovery,
    Connect {
        sink: String,
        video: tessera_desktop::cast::VideoPolicy,
    },
    Disconnect {
        session: u64,
    },
    Shutdown,
}

/// A push from the service.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Event {
    HelloAck {
        version: u32,
        /// `false` means the service cannot start a session until an operator
        /// supplies a `wfd_video_formats` value.
        video_formats_configured: bool,
    },
    Status {
        status: CastStatus,
    },
    Error {
        message: String,
    },
}

/// Write one length-prefixed JSON frame.
pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let length = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Read one length-prefixed JSON frame. `Ok(None)` is a clean EOF.
pub fn read_frame<R: Read, T: DeserializeOwned>(reader: &mut R) -> io::Result<Option<T>> {
    let mut length = [0u8; 4];
    match reader.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_be_bytes(length) as usize;
    if length > (1 << 20) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame exceeds the 1 MiB limit",
        ));
    }
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Service configuration.
#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub socket: PathBuf,
    /// Defaults to the hardware-validated 720p30 value; empty makes a Connect
    /// fail with a named refusal instead of inventing a bitfield.
    pub video_formats: String,
    pub control_port: u16,
    pub rtp_port: u16,
    pub settle: Duration,
    pub session_timeout: Duration,
    pub fps: u32,
    pub source: MediaSource,
    /// Who opens the RTSP exchange (see [`crate::cast::Opening`]).
    pub opening: crate::cast::Opening,
    /// Capture and send AAC audio alongside the video stream.
    pub audio: bool,
    pub audio_source: crate::media::AudioSourceKind,
    pub audio_bitrate_kbps: u32,
}

impl Default for DaemonOptions {
    fn default() -> Self {
        Self {
            socket: default_socket_path(),
            video_formats: crate::session::VALIDATED_VIDEO_FORMATS.to_owned(),
            control_port: crate::firewall::WFD_CONTROL_PORT,
            rtp_port: 19_000,
            settle: Duration::from_secs(4),
            session_timeout: Duration::from_secs(60),
            fps: 30,
            source: MediaSource::Desktop,
            opening: crate::cast::Opening::Initiator,
            audio: false,
            audio_source: crate::media::AudioSourceKind::System,
            audio_bitrate_kbps: 128,
        }
    }
}

/// `$XDG_RUNTIME_DIR/tessera-castd.sock`.
pub fn default_socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("tessera-castd.sock")
}

struct SessionHandle {
    id: u64,
    stop: Arc<AtomicBool>,
}

struct Subscriber {
    socket: UnixStream,
    events: mpsc::SyncSender<Event>,
}

impl Subscriber {
    // Never wait for a slow reader while holding the daemon state lock.
    // A disconnected client can resubscribe for a fresh snapshot.
    fn publish(&self, status: &CastStatus) -> bool {
        if self
            .events
            .try_send(Event::Status {
                status: status.clone(),
            })
            .is_err()
        {
            let _ = self.socket.shutdown(std::net::Shutdown::Both);
            return false;
        }
        true
    }
}

#[derive(Default)]
struct DaemonState {
    status: CastStatus,
    subscribers: Vec<Arc<Subscriber>>,
    discovery_stop: Option<Arc<AtomicBool>>,
    session: Option<SessionHandle>,
    rates: std::collections::BTreeMap<String, (tessera_desktop::cast::Priority, u8)>,
    next_session: u64,
}

/// Run the service until the socket is closed, a client sends `Shutdown`, or
/// the process receives SIGINT/SIGTERM.
pub fn run(options: DaemonOptions) -> Result<(), String> {
    let shutdown = crate::signals::install()
        .map_err(|error| format!("could not install signal handlers: {error}"))?;
    let listener = bind_socket(&options.socket)
        .map_err(|error| format!("could not bind {}: {error}", options.socket.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("could not configure {}: {error}", options.socket.display()))?;

    let mut status = CastStatus {
        service: CastServiceState::Available,
        ..CastStatus::default()
    };
    let inbound = crate::firewall::observe(options.control_port);
    let mut notes = Vec::new();
    if inbound.is_blocked() {
        notes.push(format!(
            "{}; add an ingress rule, e.g. sudo nft add rule inet filter input iifname \"p2p-*\" accept",
            inbound.describe()
        ));
    } else if matches!(inbound, crate::firewall::InboundVerdict::Unverified(_)) {
        notes.push(inbound.describe());
    }
    if options.video_formats.trim().is_empty() {
        notes.push("no [cast] video_formats configured; sessions will be refused".to_owned());
    }
    if !notes.is_empty() {
        status.last_error = Some(notes.join("; "));
    }

    let state = Arc::new(Mutex::new(DaemonState {
        status,
        ..Default::default()
    }));
    let options = Arc::new(options);

    for connection in std::iter::from_fn(|| {
        loop {
            if shutdown.load(Ordering::Relaxed) {
                return None;
            }
            match listener.accept() {
                Ok(connection) => return Some(Ok(connection)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Some(Err(error)),
            }
        }
    }) {
        let Ok((stream, _)) = connection else {
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        // The socket is mode 0600 inside the user's XDG_RUNTIME_DIR (0700), so
        // the filesystem is the boundary. A kernel SO_PEERCRED check would need
        // an unsafe/libc dependency this crate forbids, and the protocol grants
        // nothing the user could not do by running the CLI directly.
        let state = state.clone();
        let options = options.clone();
        let shutdown = shutdown.clone();
        thread::spawn(move || handle_client(stream, state, options, shutdown));
    }

    // Stop the workers before returning: an active session must unwind through
    // its group guard, or the sink keeps a P2P group after the service exits.
    stop_discovery(&state);
    if let Some(handle) = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .session
        .as_ref()
    {
        handle.stop.store(true, Ordering::Relaxed);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .session
        .is_some()
    {
        if std::time::Instant::now() >= deadline {
            log::warn!("cast service: session did not stop within 60s; exiting anyway");
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(&options.socket);
    Ok(())
}

fn handle_client(
    stream: UnixStream,
    state: Arc<Mutex<DaemonState>>,
    options: Arc<DaemonOptions>,
    shutdown: Arc<AtomicBool>,
) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    if writer
        .set_write_timeout(Some(Duration::from_secs(5)))
        .is_err()
    {
        return;
    }
    let (tx, rx) = mpsc::sync_channel::<Event>(16);
    let writer_thread = thread::spawn(move || {
        for event in rx {
            if write_frame(&mut writer, &event).is_err() {
                let _ = writer.shutdown(std::net::Shutdown::Both);
                break;
            }
        }
    });

    let client = Arc::new(Subscriber {
        socket: stream,
        events: tx,
    });
    let tx = &client.events;
    let mut reader = &client.socket;
    let mut ready = false;
    let mut subscribed = false;
    while let Ok(Some(request)) = read_frame::<_, Request>(&mut reader) {
        match request {
            Request::Hello { version } if !ready => {
                let _ = tx.send(Event::HelloAck {
                    version: PROTOCOL_VERSION,
                    video_formats_configured: !options.video_formats.trim().is_empty(),
                });
                if version != PROTOCOL_VERSION {
                    let _ = tx.send(Event::Error {
                        message: format!(
                            "protocol version {version} does not match this service ({PROTOCOL_VERSION})"
                        ),
                    });
                    break;
                }
                ready = true;
            }
            Request::Hello { .. } => break,
            _ if !ready => {
                let _ = tx.send(Event::Error {
                    message: "expected Hello before commands".into(),
                });
                break;
            }
            Request::Subscribe => {
                if !subscribed {
                    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                    if !client.publish(&state.status) {
                        break;
                    }
                    state.subscribers.push(client.clone());
                    subscribed = true;
                }
            }
            Request::StartDiscovery => start_discovery(&state, &options),
            Request::StopDiscovery => stop_discovery(&state),
            Request::Connect { sink, video } => {
                if let Err(message) = connect(&state, &options, sink, video) {
                    let _ = tx.send(Event::Error { message });
                }
            }
            Request::Disconnect { session } => disconnect(&state, session),
            Request::Shutdown => {
                shutdown.store(true, Ordering::Relaxed);
                stop_discovery(&state);
                if let Some(handle) = state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .session
                    .as_ref()
                {
                    handle.stop.store(true, Ordering::Relaxed);
                }
                // The accept loop observes the flag and performs the graceful
                // teardown, including waiting for the session's group guard.
                break;
            }
        }
    }

    if subscribed {
        state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribers
            .retain(|subscriber| !Arc::ptr_eq(subscriber, &client));
    }
    drop(client);
    let _ = writer_thread.join();
}

fn start_discovery(state: &Arc<Mutex<DaemonState>>, options: &DaemonOptions) {
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stop) = &guard.discovery_stop {
        // Clear any pending stop flag so a StopDiscovery -> StartDiscovery race
        // during teardown resumes scanning instead of letting the thread exit.
        stop.store(false, Ordering::Relaxed);
        guard.status.discovery = CastDiscovery::Scanning;
        broadcast(&mut guard);
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    guard.discovery_stop = Some(stop.clone());
    guard.status.service = CastServiceState::Available;
    guard.status.discovery = CastDiscovery::Scanning;
    broadcast(&mut guard);
    drop(guard);

    let state = state.clone();
    let control_port = options.control_port;
    thread::spawn(move || {
        // Keep one P2P radio open for the duration of discovery instead of
        // tearing down `P2P.Find` and sleeping 8 s every cycle. Polling the
        // live peer table surfaces newly found TVs in < 0.5 s and lets
        // `Connect` release the radio in < 100 ms.
        const POLL_INTERVAL: Duration = Duration::from_millis(400);
        const STOP_SLICE: Duration = Duration::from_millis(100);
        const REFIND_INTERVAL: Duration = Duration::from_secs(25);
        const RETRY_DELAY: Duration = Duration::from_secs(2);

        loop {
            if stop.load(Ordering::Relaxed) {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if stop.load(Ordering::Relaxed) {
                    guard.discovery_stop = None;
                    guard.status.discovery = CastDiscovery::Idle;
                    broadcast(&mut guard);
                    break;
                }
            }
            let radio = match crate::radio::open_system() {
                Ok(radio) => radio,
                Err(error) => {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.status.discovery = CastDiscovery::Failed;
                    guard.status.last_error = Some(error.to_string());
                    broadcast(&mut guard);
                    drop(guard);
                    sleep_interruptible(&stop, RETRY_DELAY, STOP_SLICE);
                    continue;
                }
            };
            let advertisement = crate::radio::DisplayCapabilities::source_only(control_port);
            if let Err(error) = radio
                .enable_p2p()
                .and_then(|()| radio.register_source(advertisement))
                .and_then(|()| radio.request_discovery())
            {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.status.discovery = CastDiscovery::Failed;
                guard.status.last_error = Some(error.to_string());
                broadcast(&mut guard);
                drop(guard);
                drop(radio);
                sleep_interruptible(&stop, RETRY_DELAY, STOP_SLICE);
                continue;
            }

            let mut last_find = std::time::Instant::now();
            let mut last_sinks: Option<Vec<CastSink>> = None;
            while !stop.load(Ordering::Relaxed) {
                if last_find.elapsed() >= REFIND_INTERVAL {
                    if let Err(error) = radio.request_discovery() {
                        log::warn!("castd: re-arming P2P discovery failed: {error}");
                        break;
                    }
                    last_find = std::time::Instant::now();
                }
                match radio.peers() {
                    Ok(mut peers) => {
                        crate::radio::sort_peers(&mut peers);
                        let sinks = peers_to_sinks(peers);
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        let cleared_error = guard.status.last_error.take().is_some();
                        let changed = last_sinks.as_ref() != Some(&sinks);
                        if changed || cleared_error {
                            last_sinks = Some(sinks.clone());
                            guard.status.sinks = sinks;
                            guard.status.discovery = CastDiscovery::Scanning;
                            broadcast(&mut guard);
                        }
                    }
                    Err(error) => {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.status.discovery = CastDiscovery::Failed;
                        guard.status.last_error = Some(error.to_string());
                        broadcast(&mut guard);
                        break;
                    }
                }
                sleep_interruptible(&stop, POLL_INTERVAL, STOP_SLICE);
            }
            drop(radio);
        }
    });
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration, slice: Duration) {
    let deadline = std::time::Instant::now() + total;
    while !stop.load(Ordering::Relaxed) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(slice));
    }
}

fn peers_to_sinks(peers: Vec<crate::radio::DiscoveredPeer>) -> Vec<CastSink> {
    peers
        .into_iter()
        .map(|peer| {
            let display = peer.display;
            let mut capabilities = Vec::new();
            if display.is_some_and(|display| display.sink) {
                capabilities.push(CastCapability::ScreenMirroring);
            }
            if display.is_some_and(|display| display.has_audio) {
                capabilities.push(CastCapability::Audio);
            }
            if display.is_some_and(|display| display.has_uibc) {
                capabilities.push(CastCapability::InputBackchannel);
            }
            CastSink {
                id: peer.path.clone(),
                name: peer.name.clone().unwrap_or_else(|| peer.path.clone()),
                protocol: CastProtocol::Wfd,
                capabilities,
                blocker: peer.cast_blocker().map(str::to_owned),
            }
        })
        .collect()
}

fn stop_discovery(state: &Arc<Mutex<DaemonState>>) {
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    // Keep the handle until the loop observes the flag and clears it: a session
    // that starts before the radio is released would race the discovery pass.
    if let Some(stop) = &guard.discovery_stop {
        stop.store(true, Ordering::Relaxed);
    }
    guard.status.discovery = CastDiscovery::Idle;
    broadcast(&mut guard);
}

// VA-API streams keep a stable rate contract until the next handshake.
// Ignore short samples. Back off at 1% blocked frames and recover gradually.
fn next_peak(peak: u8, frames: u64, slow_sends: u64, excess_periods: u64) -> u8 {
    let blocked = slow_sends.max(excess_periods);
    if frames < 300 {
        peak
    } else if blocked.saturating_mul(100) >= frames {
        (peak * 3 / 4).max(2)
    } else if blocked == 0 {
        (peak + 1).min(8)
    } else {
        peak
    }
}

fn connect(
    state: &Arc<Mutex<DaemonState>>,
    options: &DaemonOptions,
    sink_id: String,
    mut video: tessera_desktop::cast::VideoPolicy,
) -> Result<(), String> {
    video.validate()?;
    let automatic_rate = video.peak_mbps.is_none();
    if options.video_formats.trim().is_empty() {
        return Err(
            "no wfd_video_formats is configured for the cast service; start \
             tessera-castd with --video-formats <value>"
                .to_owned(),
        );
    }

    // A session owns the radio: stop the discovery loop and wait for it to
    // release the adapter before the session registers and forms a group.
    stop_discovery(state);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        let running = state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discovery_stop
            .is_some();
        if !running {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .discovery_stop
        .is_some()
    {
        return Err("the discovery pass did not release the radio".to_owned());
    }

    let (id, sink, stop) = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.session.is_some() {
            return Err("a casting session is already active".to_owned());
        }
        let sink = guard
            .status
            .sinks
            .iter()
            .find(|sink| sink.id == sink_id)
            .cloned()
            .ok_or_else(|| format!("sink '{sink_id}' is not in the current discovery list"))?;
        if let Some(blocker) = &sink.blocker {
            return Err(blocker.clone());
        }
        guard.next_session += 1;
        let id = guard.next_session;
        let stop = Arc::new(AtomicBool::new(false));
        guard.session = Some(SessionHandle {
            id,
            stop: stop.clone(),
        });
        guard.status.sessions = vec![CastSession {
            id,
            sink_id: sink.id.clone(),
            sink_name: sink.name.clone(),
            state: CastSessionState::Connecting,
            frames_sent: 0,
            audio: None,
            failure: None,
        }];
        broadcast(&mut guard);
        (id, sink, stop)
    };

    if automatic_rate {
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((priority, peak)) = guard.rates.get(&sink.id)
            && *priority == video.priority
        {
            video.peak_mbps = Some(*peak);
        }
    }
    let mut current_peak = None;
    let session_options = SessionOptions {
        video,
        bind: "0.0.0.0".to_owned(),
        control_port: options.control_port,
        peer: Some(sink.id.clone()),
        radio: Radio::System,
        settle: options.settle,
        video_formats: options.video_formats.clone(),
        rtp_port: options.rtp_port,
        timeout: options.session_timeout,
        fps: options.fps,
        source: options.source,
        virtual_source: false,
        duration: None,
        max_frames: None,
        stream_media: true,
        ts_file: None,
        ts_seconds: 30,
        opening: options.opening,
        audio: options.audio,
        audio_source: options.audio_source,
        audio_bitrate_kbps: options.audio_bitrate_kbps,
        stop: Some(stop),
        group_attempts: session::DEFAULT_GROUP_ATTEMPTS,
        group_retry_delay: session::DEFAULT_GROUP_RETRY_DELAY,
    };
    let state = state.clone();
    thread::spawn(move || {
        let result = session::run(&session_options, &mut |event| {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(session) = guard.status.sessions.iter_mut().find(|s| s.id == id) {
                match event {
                    SessionEvent::Listening(_) | SessionEvent::SinkConnected(_) => {
                        session.state = CastSessionState::Connecting;
                    }
                    SessionEvent::Negotiating => {
                        session.state = CastSessionState::Negotiating;
                    }
                    SessionEvent::Streaming => {
                        session.state = CastSessionState::Streaming;
                        // A live session proves inbound reachability; a stale
                        // firewall note must not read as a blocker beside it.
                        guard.status.last_error = None;
                    }
                    SessionEvent::Video {
                        timings,
                        selected,
                        peak_mbps,
                    } => {
                        current_peak = Some(peak_mbps);
                        let receivers = &mut guard.status.receivers;
                        receivers.retain(|r| r.id != sink.id);
                        let evicted = if receivers.len() >= 32 {
                            Some(receivers.remove(0).id)
                        } else {
                            None
                        };
                        receivers.push(tessera_desktop::cast::ReceiverModes {
                            id: sink.id.clone(),
                            name: sink.name.clone(),
                            timings,
                            selected,
                            peak_mbps,
                        });
                        if let Some(id) = evicted {
                            guard.rates.remove(&id);
                        }
                    }
                    SessionEvent::Stats {
                        frames_sent,
                        slow_sends,
                        excess_periods,
                        ..
                    } => {
                        session.frames_sent = frames_sent;
                        if automatic_rate && let Some(peak) = current_peak {
                            let next = next_peak(peak, frames_sent, slow_sends, excess_periods);
                            guard.rates.insert(sink.id.clone(), (video.priority, next));
                        }
                    }
                    SessionEvent::Stopped(_) => {
                        session.state = CastSessionState::Stopping;
                    }
                    SessionEvent::Failed(reason) => {
                        session.state = CastSessionState::Failed;
                        session.failure = Some(reason.clone());
                        guard.status.last_error = Some(reason);
                    }
                    SessionEvent::FirewallBlocked(description) => {
                        guard.status.last_error = Some(description);
                    }
                    SessionEvent::AudioActive(codec) => {
                        session.audio = Some(codec);
                    }
                    SessionEvent::AudioUnavailable(reason) => {
                        guard.status.last_error = Some(reason);
                    }
                    SessionEvent::RtcpUnavailable(reason) => {
                        guard.status.last_error = Some(reason);
                    }
                    SessionEvent::MediaFallback(error) => {
                        guard.status.last_error = Some(error);
                    }
                    SessionEvent::MediaEndpoint { .. }
                    | SessionEvent::RadioAuthority(_)
                    | SessionEvent::GroupFormed(_) => {}
                    SessionEvent::Trace(_) => {}
                }
            }
            broadcast(&mut guard);
        });

        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.session = None;
        if let Err(error) = result {
            guard.status.last_error = Some(error);
            let failure = guard.status.last_error.clone();
            if let Some(session) = guard.status.sessions.iter_mut().find(|s| s.id == id)
                && session.state != CastSessionState::Failed
            {
                session.state = CastSessionState::Failed;
                session.failure = failure;
            }
        } else {
            guard.status.sessions.retain(|s| s.id != id);
        }
        broadcast(&mut guard);
    });
    Ok(())
}

fn disconnect(state: &Arc<Mutex<DaemonState>>, session_id: u64) {
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(handle) = &guard.session
        && handle.id == session_id
    {
        handle.stop.store(true, Ordering::Relaxed);
    }
    if let Some(session) = guard
        .status
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    {
        session.state = CastSessionState::Stopping;
    }
    broadcast(&mut guard);
}

fn broadcast(state: &mut DaemonState) {
    state
        .subscribers
        .retain(|subscriber| subscriber.publish(&state.status));
}

fn bind_socket(path: &Path) -> io::Result<UnixListener> {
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
                format!("another cast service is listening on {}", path.display()),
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

    #[test]
    fn subscriptions_are_unique_and_end_on_eof() {
        let state = Arc::new(Mutex::new(DaemonState::default()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let connect_client = || {
            let (client, server) = UnixStream::pair().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let state = state.clone();
            let shutdown = shutdown.clone();
            let worker =
                thread::spawn(move || handle_client(server, state, Arc::default(), shutdown));
            (client, worker)
        };
        let (mut client, worker) = connect_client();
        write_frame(&mut client, &Request::Shutdown).unwrap();
        assert!(matches!(
            read_frame(&mut client).unwrap(),
            Some(Event::Error { .. })
        ));
        worker.join().unwrap();
        assert!(!shutdown.load(Ordering::Relaxed));

        let (mut client, worker) = connect_client();
        for request in [
            Request::Hello {
                version: PROTOCOL_VERSION,
            },
            Request::Subscribe,
            Request::Subscribe,
        ] {
            write_frame(&mut client, &request).unwrap();
        }
        assert!(matches!(
            read_frame(&mut client).unwrap(),
            Some(Event::HelloAck { .. })
        ));
        assert!(matches!(
            read_frame(&mut client).unwrap(),
            Some(Event::Status { .. })
        ));
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(read_frame::<_, Event>(&mut client).unwrap().is_none());
        worker.join().unwrap();
        assert!(state.lock().unwrap().subscribers.is_empty());
    }

    #[test]
    fn automatic_rate_accounts_for_long_stalls_and_sample_size() {
        assert_eq!(next_peak(3, 1265, 12, 22), 2);
        assert_eq!(next_peak(4, 299, 10, 80), 4);
        assert_eq!(next_peak(4, 300, 3, 0), 3);
        assert_eq!(next_peak(2, 300, 4, 8), 2);
        assert_eq!(next_peak(4, 300, 1, 0), 4);
        assert_eq!(next_peak(4, 300, 0, 0), 5);
        assert_eq!(next_peak(8, 300, 0, 0), 8);
    }

    #[test]
    fn frames_round_trip_and_a_clean_eof_is_none() {
        let mut buffer = Vec::new();
        let request = Request::Connect {
            video: Default::default(),
            sink: "peer-1".to_owned(),
        };
        write_frame(&mut buffer, &request).expect("write frame");

        let mut cursor = std::io::Cursor::new(buffer.clone());
        let decoded: Option<Request> = read_frame(&mut cursor).expect("read frame");
        assert!(matches!(
            decoded,
            Some(Request::Connect { sink, .. }) if sink == "peer-1"
        ));
        assert!(
            read_frame::<_, Request>(&mut cursor)
                .expect("clean EOF")
                .is_none()
        );
    }

    #[test]
    fn an_oversized_frame_is_refused() {
        let mut cursor = std::io::Cursor::new(vec![0x00, 0x20, 0x00, 0x00]);
        let error = read_frame::<_, Request>(&mut cursor).expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_non_socket_at_the_path_is_never_replaced() {
        let directory = std::env::temp_dir().join(format!(
            "tessera-castd-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).expect("create temp dir");
        let path = directory.join("castd.sock");
        std::fs::write(&path, b"not a socket").expect("write file");
        let error = bind_socket(&path).expect_err("must refuse");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        let _ = std::fs::remove_dir_all(directory);
    }
}
