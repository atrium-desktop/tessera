//! Client and supervisor for the optional out-of-process cast service
//! (ADR-0188, ADR-0192, ADR-0338).
//!
//! When built with `--features miracast`, the compositor supervises one
//! `tessera-castd` process, speaks its control protocol over a per-user Unix
//! socket, and publishes the service's `CastStatus` snapshots. When built
//! without `miracast` (the default), `CastHandle` is a zero-cost stub that
//! spawns no thread or daemon and leaves `CastServiceState::Unavailable`.

#[cfg(feature = "miracast")]
mod imp {
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use tessera_cast::daemon::{self, Event, Request};
    use tessera_cast::media::AudioSourceKind;
    use tessera_cast::session::MediaSource;
    use tessera_desktop::system::{CastDiscovery, CastServiceState, CastStatus};

    /// How long the client waits before trying a missing service again.
    const RECONNECT_DELAY: Duration = Duration::from_secs(1);
    /// Backoff after the daemon exits on its own.
    const RESTART_BACKOFF: Duration = Duration::from_secs(2);

    /// The `[cast]` configuration handed to the service on spawn.
    #[derive(Debug, Clone)]
    struct CastServiceOptions {
        /// Defaults to the hardware-validated 720p30 value; empty refuses a session
        /// with a named reason.
        video_formats: String,
        source: MediaSource,
        opening: tessera_cast::cast::Opening,
        /// Capture and send AAC audio alongside the video stream.
        audio: bool,
        audio_source: AudioSourceKind,
        audio_bitrate_kbps: u32,
        fps: u32,
        control_port: u16,
        rtp_port: u16,
        settle: Duration,
        session_timeout: Duration,
    }

    impl From<tessera_config::CastConfig> for CastServiceOptions {
        fn from(cast_config: tessera_config::CastConfig) -> Self {
            Self {
                video_formats: cast_config.video_formats,
                source: match cast_config.source {
                    tessera_config::CastSource::Desktop => MediaSource::Desktop,
                    tessera_config::CastSource::Pattern => MediaSource::Pattern,
                },
                opening: match cast_config.opening {
                    tessera_config::CastOpening::Sink => tessera_cast::cast::Opening::Sink,
                    tessera_config::CastOpening::Source => tessera_cast::cast::Opening::Initiator,
                },
                audio: cast_config.audio,
                audio_source: match cast_config.audio_source {
                    tessera_config::CastAudioSource::System => AudioSourceKind::System,
                    tessera_config::CastAudioSource::Microphone => AudioSourceKind::Microphone,
                },
                audio_bitrate_kbps: cast_config.audio_bitrate_kbps,
                fps: cast_config.fps,
                control_port: cast_config.control_port,
                rtp_port: cast_config.rtp_port,
                settle: Duration::from_secs(cast_config.settle_seconds),
                session_timeout: Duration::from_secs(cast_config.session_timeout_seconds),
            }
        }
    }

    /// Non-blocking handle to the cast service.
    const CAST_COMMAND_QUEUE_CAPACITY: usize = 64;

    pub struct CastHandle {
        commands: mpsc::SyncSender<Request>,
        snapshot: Arc<Mutex<CastStatus>>,
    }

    impl CastHandle {
        /// Whether this build includes the optional Miracast integration.
        pub const fn is_enabled(&self) -> bool {
            true
        }

        /// Start the service and its client from the `[cast]` configuration.
        pub fn spawn_from_config(config: tessera_config::CastConfig) -> Self {
            Self::spawn_auto(config.into())
        }

        /// Start the service and its client from resolved service options.
        fn spawn_auto(options: CastServiceOptions) -> Self {
            let socket = daemon::default_socket_path();
            let snapshot = Arc::new(Mutex::new(CastStatus {
                service: CastServiceState::Unavailable,
                ..CastStatus::default()
            }));
            let (commands, command_rx) = mpsc::sync_channel(CAST_COMMAND_QUEUE_CAPACITY);
            let thread_snapshot = snapshot.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("tessera-cast".into())
                .spawn(move || {
                    // Keep `nice 0` (not `mark_background`'s `+10`) so the
                    // spawned `tessera-castd` and its GStreamer/ffmpeg media
                    // pipeline are never CPU-starved during live casting.
                    crate::runtime::sched::mark_session_spawner();
                    run_client(socket, options, thread_snapshot, command_rx)
                })
            {
                log::error!("failed to spawn the cast service client: {err}");
            }
            Self { commands, snapshot }
        }

        /// Read without waiting on the service worker.
        pub fn try_snapshot(&self) -> Option<CastStatus> {
            self.snapshot.try_lock().ok().map(|status| status.clone())
        }

        pub fn start_discovery(&self) {
            let _ = self.commands.try_send(Request::StartDiscovery);
        }

        pub fn stop_discovery(&self) {
            let _ = self.commands.try_send(Request::StopDiscovery);
        }

        pub fn connect(&self, sink: String, video: tessera_desktop::cast::VideoPolicy) {
            let _ = self.commands.try_send(Request::Connect { sink, video });
        }

        pub fn disconnect(&self, session: u64) {
            let _ = self.commands.try_send(Request::Disconnect { session });
        }
    }

    /// A per-user daemon can outlive the compositor across an upgrade.
    fn negotiate_service(stream: &mut UnixStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        daemon::write_frame(
            stream,
            &Request::Hello {
                version: daemon::PROTOCOL_VERSION,
            },
        )?;
        match daemon::read_frame(stream)? {
            Some(Event::HelloAck {
                version: daemon::PROTOCOL_VERSION,
                ..
            }) => stream.set_read_timeout(None),
            Some(Event::HelloAck { version, .. }) => Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                format!(
                    "cast service protocol {version} incompatible with {}",
                    daemon::PROTOCOL_VERSION
                ),
            )),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "missing cast service handshake",
            )),
        }
    }

    fn run_client(
        socket: PathBuf,
        options: CastServiceOptions,
        snapshot: Arc<Mutex<CastStatus>>,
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

            // Connect before spawning: if another VT's compositor for the same
            // user already owns a live `tessera-castd`, reuse it instead of
            // spawning a redundant daemon that fails on AddrInUse.
            let stream = match UnixStream::connect(&socket) {
                Ok(stream) => stream,
                Err(_) => {
                    if child.is_none() && Instant::now() >= next_spawn {
                        child = spawn_daemon(&socket, &options);
                        if child.is_none() {
                            next_spawn = Instant::now() + RESTART_BACKOFF;
                        }
                    }
                    match UnixStream::connect(&socket) {
                        Ok(stream) => stream,
                        Err(_) => {
                            {
                                let mut status = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                                status.service = CastServiceState::Unavailable;
                                status.discovery = CastDiscovery::Idle;
                                status.sessions.clear();
                                status.last_error =
                                    Some("the cast service is not reachable".to_owned());
                            }
                            std::thread::sleep(RECONNECT_DELAY);
                            continue;
                        }
                    }
                }
            };

            let mut stream = stream;
            if let Err(error) = negotiate_service(&mut stream) {
                {
                    let mut status = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    status.service = CastServiceState::Unavailable;
                    status.discovery = CastDiscovery::Idle;
                    status.sessions.clear();
                    status.last_error = Some(error.to_string());
                }
                std::thread::sleep(RECONNECT_DELAY);
                continue;
            }
            let Ok(mut writer) = stream.try_clone() else {
                continue;
            };
            let Ok(shutdown_handle) = stream.try_clone() else {
                continue;
            };
            let (events_tx, events_rx) = mpsc::channel();
            let mut reader = stream;
            let reader_thread = std::thread::spawn(move || {
                crate::runtime::sched::mark_background();
                while let Ok(Some(event)) = daemon::read_frame::<_, Event>(&mut reader) {
                    if events_tx.send(event).is_err() {
                        break;
                    }
                }
            });
            let _ = daemon::write_frame(&mut writer, &Request::Subscribe);
            {
                let mut status = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                status.service = CastServiceState::Available;
            }

            loop {
                match events_rx.try_recv() {
                    Ok(event) => apply_event(&snapshot, event),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => break,
                }

                match commands.recv_timeout(Duration::from_millis(100)) {
                    Ok(request) => {
                        if daemon::write_frame(&mut writer, &request).is_err() {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        let _ = daemon::write_frame(&mut writer, &Request::Shutdown);
                        let _ = shutdown_handle.shutdown(Shutdown::Both);
                        let _ = reader_thread.join();
                        if let Some(mut child) = child.take() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                        return;
                    }
                }
            }

            let _ = shutdown_handle.shutdown(Shutdown::Both);
            let _ = reader_thread.join();
            {
                let mut status = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                status.service = CastServiceState::Unavailable;
                status.discovery = CastDiscovery::Idle;
                status.sessions.clear();
                status.last_error = Some("the cast service is not reachable".to_owned());
            }
            std::thread::sleep(RECONNECT_DELAY);
        }
    }

    fn spawn_daemon(socket: &Path, options: &CastServiceOptions) -> Option<Child> {
        let program = crate::runtime::trusted_sibling_program("tessera-castd").ok()?;
        let mut command = Command::new(program);
        command
            .arg("--socket")
            .arg(socket)
            // An explicit empty value disables sessions. Omitting it restores the daemon default.
            .arg("--video-formats")
            .arg(&options.video_formats)
            .arg("--source")
            .arg(match options.source {
                MediaSource::Desktop => "desktop",
                MediaSource::Pattern => "pattern",
            })
            .arg("--opening")
            .arg(match options.opening {
                tessera_cast::cast::Opening::Sink => "sink",
                tessera_cast::cast::Opening::Source | tessera_cast::cast::Opening::Initiator => {
                    "source"
                }
            })
            .arg("--fps")
            .arg(options.fps.to_string())
            .arg("--audio-source")
            .arg(options.audio_source.as_str())
            .arg("--audio-bitrate")
            .arg(options.audio_bitrate_kbps.to_string())
            .arg("--port")
            .arg(options.control_port.to_string())
            .arg("--rtp-port")
            .arg(options.rtp_port.to_string())
            .arg("--settle")
            .arg(options.settle.as_secs().to_string())
            .arg("--timeout")
            .arg(options.session_timeout.as_secs().to_string());
        if options.audio {
            command.arg("--audio");
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    }

    fn apply_event(snapshot: &Arc<Mutex<CastStatus>>, event: Event) {
        let mut status = snapshot.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            Event::Status { status: next } => *status = next,
            Event::HelloAck { .. } => status.service = CastServiceState::Available,
            Event::Error { message } => status.last_error = Some(message),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn validate_daemon_version_before_sending_any_policy() {
            for version in [1, daemon::PROTOCOL_VERSION] {
                let (mut client, mut server) = UnixStream::pair().unwrap();
                daemon::write_frame(
                    &mut server,
                    &Event::HelloAck {
                        version,
                        video_formats_configured: true,
                    },
                )
                .unwrap();
                assert_eq!(
                    negotiate_service(&mut client).is_ok(),
                    version == daemon::PROTOCOL_VERSION
                );
                assert!(matches!(
                    daemon::read_frame::<_, Request>(&mut server).unwrap(),
                    Some(Request::Hello {
                        version: daemon::PROTOCOL_VERSION
                    })
                ));
            }
        }

        #[test]
        fn a_status_event_replaces_the_snapshot_and_an_error_is_named() {
            let snapshot = Arc::new(Mutex::new(CastStatus::default()));
            apply_event(
                &snapshot,
                Event::Status {
                    status: CastStatus {
                        service: CastServiceState::Available,
                        discovery: CastDiscovery::Scanning,
                        ..CastStatus::default()
                    },
                },
            );
            let status = snapshot.lock().expect("snapshot").clone();
            assert_eq!(status.service, CastServiceState::Available);
            assert_eq!(status.discovery, CastDiscovery::Scanning);

            apply_event(
                &snapshot,
                Event::Error {
                    message: "no video formats".to_owned(),
                },
            );
            assert_eq!(
                snapshot.lock().expect("snapshot").last_error.as_deref(),
                Some("no video formats")
            );
        }
    }
}

#[cfg(not(feature = "miracast"))]
mod imp {
    use tessera_desktop::system::CastStatus;

    /// Zero-cost stub when `miracast` is not compiled in (ADR-0338).
    pub struct CastHandle;

    impl CastHandle {
        /// Whether this build includes the optional Miracast integration.
        pub const fn is_enabled(&self) -> bool {
            false
        }

        pub fn spawn_from_config(_config: tessera_config::CastConfig) -> Self {
            Self
        }

        pub fn try_snapshot(&self) -> Option<CastStatus> {
            None
        }

        pub fn start_discovery(&self) {}

        pub fn stop_discovery(&self) {}

        pub fn connect(&self, _sink: String, _video: tessera_desktop::cast::VideoPolicy) {}

        pub fn disconnect(&self, _session: u64) {}
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn stub_cast_handle_reports_no_snapshot_and_ignores_commands() {
            let handle = CastHandle::spawn_from_config(tessera_config::CastConfig::default());
            assert!(!handle.is_enabled());
            assert!(handle.try_snapshot().is_none());
            handle.start_discovery();
            handle.stop_discovery();
            handle.connect(
                "sink-1".to_owned(),
                tessera_desktop::cast::VideoPolicy::default(),
            );
            handle.disconnect(1);
        }
    }
}

pub use imp::CastHandle;
