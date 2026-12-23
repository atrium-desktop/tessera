use super::*;
use std::path::PathBuf;

fn frame(stream_id: u64) -> StreamFramePayload {
    StreamFramePayload::Pixels(StreamPixelFrame {
        stream_id,
        sequence: 1,
        width: 2,
        height: 2,
        stride: 8,
        format: StreamPixelFormat::Bgra8,
        damage: vec![tessera_primitives::Rect::new(0, 0, 2, 2)],
        dropped: 0,
        pixels: Arc::from(&[7u8; 16][..]),
    })
}

/// A `Server` without a listener: the lane bookkeeping under test lives
/// behind `push_stream_frame`, which never touches the accept thread.
fn bare_server() -> Server {
    Server {
        _accept: thread::spawn(|| {}),
        _socket: crate::socket_paths::SocketGuard::bind(PathBuf::new())
            .expect("empty path is never a live socket"),
        subs: Arc::new(Mutex::new(HashMap::new())),
        journal_broadcaster: JournalBroadcaster::default(),
        event_filter: Arc::new(Mutex::new(None)),
        streams: Arc::new(Mutex::new(HashMap::new())),
        wake: Arc::new(RequestWake::default()),
    }
}

fn add_lane(server: &Server, stream_id: u64, tx: SyncSender<Outbound>) {
    add_lane_at_version(server, stream_id, tx, PROTOCOL_VERSION);
}

fn add_lane_at_version(server: &Server, stream_id: u64, tx: SyncSender<Outbound>, version: u32) {
    server.streams.lock().unwrap().insert(
        stream_id,
        StreamLane {
            conn_id: 1,
            tx,
            scope: LiveScopeBinding {
                connection_id: 1,
                session: tessera_authority::authority::ActorSessionId(1),
                name: None,
                principal: None,
                delegated_subject: None,
                fallback: Scope::unscoped(),
            },
            target: tessera_protocol::schema::StreamTarget::Output { output: None },
            version,
            lease_deadline: Arc::new(Mutex::new(std::time::Instant::now())),
            queued: Arc::new(AtomicU32::new(0)),
        },
    );
}

#[test]
fn accept_thread_runs_caller_thread_init_hook() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static HOOK_CALLED: AtomicBool = AtomicBool::new(false);
    fn mark_hook() {
        HOOK_CALLED.store(true, Ordering::SeqCst);
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let sock = dir.path().join("ipc-hook.sock");
    let _server = Server::start_with_journal_broadcaster_and_thread_init(
        &sock,
        Arc::new(StreamHandler::new()),
        JournalBroadcaster::default(),
        Some(mark_hook),
    )
    .expect("start server");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !HOOK_CALLED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        HOOK_CALLED.load(Ordering::SeqCst),
        "tessera-ipc-accept must execute on_accept_start before entering the accept loop"
    );
}

#[test]
fn stream_lane_bounds_queued_frames_at_lane_depth() {
    let server = bare_server();
    // Nobody drains the receiver, so the writer never decrements
    // `queued`: the lane fills exactly at STREAM_LANE_DEPTH and further
    // pushes drop instead of queueing (ADR-0052 backpressure).
    let (tx, _rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    add_lane(&server, 1, tx);
    for _ in 0..STREAM_LANE_DEPTH {
        assert!(server.push_stream_frame(frame(1)));
    }
    assert!(!server.push_stream_frame(frame(1)));
    // Unknown streams refuse without queueing.
    assert!(!server.push_stream_frame(frame(99)));
}

#[test]
fn stream_lane_refills_as_the_writer_drains() {
    let server = bare_server();
    let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    add_lane(&server, 1, tx);
    for _ in 0..STREAM_LANE_DEPTH {
        assert!(server.push_stream_frame(frame(1)));
    }
    // Simulate the writer consuming and decrementing.
    let mut drained = 0;
    while let Ok(Outbound::StreamFrame { queued, .. }) = rx.try_recv() {
        queued.fetch_sub(1, Ordering::AcqRel);
        drained += 1;
    }
    assert_eq!(drained, STREAM_LANE_DEPTH);
    assert!(server.push_stream_frame(frame(1)));
}

#[test]
fn slow_event_and_journal_subscribers_are_evicted_without_blocking() {
    let server = bare_server();
    let (event_tx, _event_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    for _ in 0..OUTBOUND_QUEUE_DEPTH {
        event_tx
            .try_send(Outbound::Event(Event::WindowsChanged))
            .unwrap();
    }
    server.subs.lock().unwrap().insert(
        1,
        SubscriptionLane {
            tx: event_tx,
            shutdown: None,
            filter: None,
            topics: None,
            version: tessera_protocol::PROTOCOL_VERSION,
        },
    );
    server.broadcast(Event::WorkspaceChanged);
    assert!(server.subs.lock().unwrap().is_empty());

    let (journal_tx, _journal_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    for _ in 0..OUTBOUND_QUEUE_DEPTH {
        journal_tx
            .try_send(Outbound::Event(Event::WindowsChanged))
            .unwrap();
    }
    server
        .journal_broadcaster
        .subscribers
        .lock()
        .unwrap()
        .insert(
            2,
            SubscriptionLane {
                tx: journal_tx,
                shutdown: None,
                filter: None,
                topics: None,
                version: tessera_protocol::PROTOCOL_VERSION,
            },
        );
    server
        .journal_broadcaster
        .broadcast(Arc::new(tessera_protocol::journal::JournalEntry {
            seq: 1,
            ts_mono_ms: 1,
            ts_wall_ms: 1_700_000_000_000,
            topic: tessera_protocol::EventTopic::Authority,
            correlation_id: None,
            origin: tessera_protocol::journal::Origin::Internal,
            mutation: tessera_protocol::journal::JournalMutation::CapabilityUse {
                session: tessera_authority::authority::ActorSessionId(1),
                principal: None,
                capability: ActorCapability::IdleInhibit,
                action: tessera_protocol::journal::CapabilityUseAction::Enable,
            },
            effect: tessera_protocol::journal::Effect::Applied,
        }));
    assert!(
        server
            .journal_broadcaster
            .subscribers
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn connection_permits_are_bounded_and_released_on_drop() {
    let active = Arc::new(AtomicU32::new(MAX_CONNECTIONS - 1));
    let permit = ConnectionPermit::acquire(&active).expect("last permit");
    assert_eq!(active.load(Ordering::Acquire), MAX_CONNECTIONS);
    assert!(ConnectionPermit::acquire(&active).is_none());
    drop(permit);
    assert_eq!(active.load(Ordering::Acquire), MAX_CONNECTIONS - 1);
    assert!(ConnectionPermit::acquire(&active).is_some());
}

#[test]
fn full_subscription_lane_shuts_down_its_connection() {
    use std::io::Read as _;

    let (server, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    let (tx, _rx) = mpsc::sync_channel(1);
    tx.try_send(Outbound::Event(Event::WindowsChanged)).unwrap();
    let lane = SubscriptionLane {
        tx,
        shutdown: Some(Arc::new(server)),
        filter: None,
        topics: None,
        version: tessera_protocol::PROTOCOL_VERSION,
    };
    assert!(!lane.try_send(Outbound::Event(Event::WorkspaceChanged)));
    let mut byte = [0u8; 1];
    assert_eq!(peer.read(&mut byte).unwrap(), 0);
}

#[test]
fn journal_broadcaster_filters_by_topic_with_zero_copy_arc() {
    let server = bare_server();
    let (mcp_tx, mcp_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    let (all_tx, all_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    {
        let mut subs = server.journal_broadcaster.subscribers.lock().unwrap();
        subs.insert(
            1,
            SubscriptionLane {
                tx: mcp_tx,
                shutdown: None,
                filter: None,
                topics: Some(vec![tessera_protocol::EventTopic::Mcp]),
                version: tessera_protocol::PROTOCOL_VERSION,
            },
        );
        subs.insert(
            2,
            SubscriptionLane {
                tx: all_tx,
                shutdown: None,
                filter: None,
                topics: None,
                version: tessera_protocol::PROTOCOL_VERSION,
            },
        );
    }

    let auth_entry = Arc::new(tessera_protocol::journal::JournalEntry {
        seq: 1,
        ts_mono_ms: 10,
        ts_wall_ms: 1_700_000_000_010,
        topic: tessera_protocol::EventTopic::Authority,
        correlation_id: None,
        origin: tessera_protocol::journal::Origin::Internal,
        mutation: tessera_protocol::journal::JournalMutation::ScopeClaim {
            scope: "test".into(),
        },
        effect: tessera_protocol::journal::Effect::Applied,
    });
    server
        .journal_broadcaster
        .broadcast(Arc::clone(&auth_entry));
    assert!(
        mcp_rx.try_recv().is_err(),
        "mcp lane must ignore authority events"
    );
    match all_rx.try_recv().unwrap() {
        Outbound::JournalEvent(received) => assert!(Arc::ptr_eq(&received, &auth_entry)),
        other => panic!("expected JournalEvent, got {other:?}"),
    }

    let mcp_entry = Arc::new(tessera_protocol::journal::JournalEntry {
        seq: 2,
        ts_mono_ms: 20,
        ts_wall_ms: 1_700_000_000_020,
        topic: tessera_protocol::EventTopic::Mcp,
        correlation_id: Some(77),
        origin: tessera_protocol::journal::Origin::Ipc { conn_id: 9 },
        mutation: tessera_protocol::journal::JournalMutation::External {
            topic: tessera_protocol::EventTopic::Mcp,
            source: "tessera-mcp".into(),
            kind: "tool.invoked".into(),
            detail: Some(serde_json::json!({"tool": "list_windows"})),
        },
        effect: tessera_protocol::journal::Effect::Applied,
    });
    server.journal_broadcaster.broadcast(Arc::clone(&mcp_entry));
    for rx in [&mcp_rx, &all_rx] {
        match rx.try_recv().unwrap() {
            Outbound::JournalEvent(received) => assert!(Arc::ptr_eq(&received, &mcp_entry)),
            other => panic!("expected JournalEvent, got {other:?}"),
        }
    }
}

#[test]
fn end_stream_unregisters_and_notifies_the_client() {
    let server = bare_server();
    let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    add_lane(&server, 7, tx);
    server.end_stream(7, "output geometry changed");
    assert!(!server.push_stream_frame(frame(7)));
    match rx.recv().unwrap() {
        Outbound::Event(Event::StreamEnded { stream_id, reason }) => {
            assert_eq!(stream_id, 7);
            assert_eq!(reason, "output geometry changed");
        }
        other => panic!("expected StreamEnded, got {other:?}"),
    }
    // Ending an unknown stream is a no-op.
    server.end_stream(7, "again");
    assert!(rx.try_recv().is_err());
}

#[test]
fn stream_geometry_changed_keeps_the_lane_and_gates_on_version() {
    let server = bare_server();
    // A version-29 lane is notified and stays registered: the stream is
    // frozen, not ended.
    let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    add_lane_at_version(&server, 3, tx, 29);
    assert!(server.stream_geometry_changed(3, 2560, 1440));
    match rx.recv().unwrap() {
        Outbound::Event(Event::StreamGeometryChanged {
            stream_id,
            width,
            height,
        }) => {
            assert_eq!((stream_id, width, height), (3, 2560, 1440));
        }
        other => panic!("expected StreamGeometryChanged, got {other:?}"),
    }
    assert!(server.streams.lock().unwrap().contains_key(&3));

    // A pre-29 lane cannot decode the event: nothing is sent, and the
    // client simply observes frames stop.
    let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    add_lane_at_version(&server, 4, tx, 28);
    assert!(server.stream_geometry_changed(4, 2560, 1440));
    assert!(rx.try_recv().is_err());
    assert!(server.streams.lock().unwrap().contains_key(&4));

    // Unknown streams report false.
    assert!(!server.stream_geometry_changed(99, 1, 1));
}

#[test]
fn authenticated_subject_cannot_cross_agent_interaction_domain_ownership() {
    let mut model = tessera_authority::interaction_domain::InteractionDomainModel::new();
    let own = model.create_agent_interaction_domain_for_subject(
        "own",
        tessera_authority::interaction_domain::SeatCapabilities::POINTER_KEYBOARD,
        Some("prin_a".into()),
    );
    let other = model.create_agent_interaction_domain_for_subject(
        "other",
        tessera_authority::interaction_domain::SeatCapabilities::POINTER_KEYBOARD,
        Some("prin_b".into()),
    );
    let snapshot = model.snapshot();

    let own_revoke = InteractionDomainAction::Revoke {
        interaction_domain: own.interaction_domain,
        fallback: tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
        expected_revision: None,
    };
    assert!(authorize_subject_interaction_domain_action("prin_a", &own_revoke, &snapshot).is_ok());

    let other_revoke = InteractionDomainAction::Revoke {
        interaction_domain: other.interaction_domain,
        fallback: tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
        expected_revision: None,
    };
    assert!(
        authorize_subject_interaction_domain_action("prin_a", &other_revoke, &snapshot).is_err()
    );
    assert!(subject_owns_interaction_domain(
        &snapshot,
        "prin_b",
        other.interaction_domain
    ));
    assert!(!subject_owns_interaction_domain(
        &snapshot,
        "prin_a",
        other.interaction_domain
    ));
}

/// Minimal handler for the stream dispatch paths: always permits the
/// "stream" scope, records the dmabuf opt-in gate and slot releases, and
/// answers a dmabuf start with a real three-slot descriptor table.
struct StreamHandler {
    rates: Mutex<Vec<(u64, u32)>>,
    starts: Mutex<Vec<bool>>,
    releases: Mutex<Vec<(u64, u32)>>,
    targets: Mutex<Vec<tessera_protocol::schema::StreamTarget>>,
    cursors: Mutex<Vec<tessera_protocol::schema::StreamCursorMode>>,
}

impl StreamHandler {
    fn new() -> Self {
        Self {
            rates: Mutex::new(Vec::new()),
            starts: Mutex::new(Vec::new()),
            releases: Mutex::new(Vec::new()),
            targets: Mutex::new(Vec::new()),
            cursors: Mutex::new(Vec::new()),
        }
    }
}

fn test_memfd(byte: u8) -> std::os::fd::OwnedFd {
    use std::io::Write as _;
    use std::os::fd::FromRawFd as _;
    // SAFETY: the name is a static NUL-terminated C string and the flags are
    // the documented memfd_create bitset.
    let fd = unsafe { libc::memfd_create(c"tessera-ipc-test".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create failed");
    // SAFETY: `fd` is a fresh owned descriptor.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(&[byte]).unwrap();
    file.into()
}

impl Handler for StreamHandler {
    fn policy_caps(&self) -> ConnectionCapabilities {
        ConnectionCapabilities {
            query: true,
            control: true,
            input: false,
            session: false,
            interaction_domain: false,
        }
    }
    fn windows(&self) -> Vec<tessera_desktop::window::Window> {
        Vec::new()
    }
    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        tessera_desktop::workspace::WorkspaceSnapshot {
            outputs: Vec::new(),
        }
    }
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }
    fn enumerate_outputs(&self) -> Vec<tessera_protocol::schema::OutputInfo> {
        vec![
            tessera_protocol::schema::OutputInfo {
                connector: "HDMI-A-1".into(),
                primary: true,
                rect: tessera_primitives::Rect::new(0, 0, 1920, 1080),
                kind: tessera_desktop::output::OutputKind::External,
                geometry: Some(tessera_desktop::output::OutputGeometry::default()),
                available_modes: Some(Vec::new()),
                role: tessera_desktop::output::OutputRole::Extend,
                role_source: tessera_desktop::output::OutputRoleSource::Auto,
                vrr: tessera_protocol::schema::OutputVrrStatus::default(),
                scanout_device: Default::default(),
            },
            tessera_protocol::schema::OutputInfo {
                connector: "DP-1".into(),
                primary: false,
                rect: tessera_primitives::Rect::new(1920, 0, 2560, 1440),
                kind: tessera_desktop::output::OutputKind::External,
                geometry: Some(tessera_desktop::output::OutputGeometry::default()),
                available_modes: Some(Vec::new()),
                role: tessera_desktop::output::OutputRole::Extend,
                role_source: tessera_desktop::output::OutputRoleSource::Auto,
                vrr: tessera_protocol::schema::OutputVrrStatus::default(),
                scanout_device: Default::default(),
            },
        ]
    }
    fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
        tessera_protocol::journal::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }
    fn resolve_scope(&self, name: &str) -> Option<Scope> {
        (name == "stream").then(|| Scope {
            ops: Some(vec![
                ActorCapability::ObserveOutputs,
                ActorCapability::StreamOutput,
            ]),
            ..Scope::default()
        })
    }
    fn stream_output_start(
        &self,
        _conn_id: u64,
        _max_fps: Option<u32>,
        target: tessera_protocol::schema::StreamTarget,
        allow_dmabuf: bool,
        cursor: tessera_protocol::schema::StreamCursorMode,
    ) -> Result<StreamInfo, String> {
        self.starts.lock().unwrap().push(allow_dmabuf);
        self.targets.lock().unwrap().push(target);
        self.cursors.lock().unwrap().push(cursor);
        let (format, slots) = if allow_dmabuf {
            (
                StreamPixelFormat::Dmabuf {
                    drm_format: 0x3432_5258,
                    modifier: 0,
                },
                Some(StreamSlotTable {
                    stride: 8,
                    byte_len: 16,
                    fds: (0..3u8).map(test_memfd).collect(),
                }),
            )
        } else {
            (StreamPixelFormat::Bgra8, None)
        };
        Ok(StreamInfo {
            stream_id: 1,
            width: 2,
            height: 2,
            format,
            slots,
        })
    }
    fn stream_output_pace(&self, _conn: u64, stream_id: u64, max_fps: u32) -> Result<(), String> {
        self.rates.lock().unwrap().push((stream_id, max_fps));
        Ok(())
    }
    fn stream_buffer_release(&self, stream_id: u64, slot: u32) {
        self.releases.lock().unwrap().push((stream_id, slot));
    }
    fn command(&self, _conn_id: u64, _subject: Option<&str>, _cmd: Command) -> Result<(), String> {
        Ok(())
    }
}

fn stream_hello(version: u32) -> Request {
    Request::Hello {
        version,
        caps: ConnectionCapabilities {
            query: true,
            control: true,
            input: false,
            session: false,
            interaction_domain: false,
        },
        scope: Some("stream".to_owned()),
        lease: Some(tessera_protocol::schema::LeaseRequest { ttl_ms: 60_000 }),
        agent: None,
        delegated_subject: None,
    }
}

/// Drive one connection on a scoped thread; returns its client end and the
/// writer-channel receiver. The loop exits when the client end drops.
/// `peer_pid` stands in for the accept-time SO_PEERCRED pid; the identity
/// hooks on the handler decide what it resolves to.
fn spawn_connection<'scope, 'env>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    handler: &'env StreamHandler,
    streams: &'env Mutex<HashMap<u64, StreamLane>>,
    conn_id: u64,
    version: u32,
) -> (UnixStream, mpsc::Receiver<Outbound>)
where
    'env: 'scope,
{
    let (server_end, mut client) = UnixStream::pair().unwrap();
    let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    let subs = Mutex::new(HashMap::new());
    let journal_subs = Mutex::new(HashMap::new());
    let next_sub = AtomicU64::new(0);
    let next_lease = AtomicU64::new(1);
    scope.spawn(move || {
        let mut read = server_end.try_clone().unwrap();
        let shutdown = Arc::new(server_end);
        let wake = RequestWake::default();
        drive_read_loop(
            &mut read,
            &tx,
            handler,
            &subs,
            &journal_subs,
            streams,
            &next_sub,
            &next_lease,
            &shutdown,
            &wake,
            conn_id,
            std::process::id(),
        )
    });
    write_msg(&mut client, &stream_hello(version)).unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
        Outbound::Response(Response::Hello { version: got, .. }) => {
            assert_eq!(got, version.min(PROTOCOL_VERSION));
        }
        other => panic!("expected Hello reply, got {other:?}"),
    }
    (client, rx)
}

fn recv_response(rx: &mpsc::Receiver<Outbound>) -> Response {
    match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
        Outbound::Response(response) => response,
        other => panic!("expected a plain response, got {other:?}"),
    }
}

#[test]
fn dmabuf_stream_start_requires_opt_in_and_protocol_25() {
    let handler = StreamHandler::new();
    let streams = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        // An opted-in client speaking an older protocol gets SHM pixels.
        let (mut client24, rx24) = spawn_connection(scope, &handler, &streams, 1, 24);
        write_msg(
            &mut client24,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Output { output: None },
                dmabuf: Some(true),
                cursor: None,
            },
        )
        .unwrap();
        match recv_response(&rx24) {
            Response::StreamOutputStarted {
                format,
                slots,
                slot_stride,
                slot_bytes,
                ..
            } => {
                assert_eq!(format, StreamPixelFormat::Bgra8);
                assert_eq!((slots, slot_stride, slot_bytes), (None, None, None));
            }
            other => panic!("expected StreamOutputStarted, got {other:?}"),
        }
        drop(client24);

        // A v25 client that did not opt in gets SHM pixels as well.
        let (mut client25, rx25) = spawn_connection(scope, &handler, &streams, 2, 25);
        write_msg(
            &mut client25,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Output { output: None },
                dmabuf: None,
                cursor: None,
            },
        )
        .unwrap();
        match recv_response(&rx25) {
            Response::StreamOutputStarted { format, slots, .. } => {
                assert_eq!(format, StreamPixelFormat::Bgra8);
                assert_eq!(slots, None);
            }
            other => panic!("expected StreamOutputStarted, got {other:?}"),
        }
        drop(client25);

        // Opt-in at 25: the reply carries the slot metadata and the slot
        // descriptors follow on the writer channel.
        let (mut client25, rx25) = spawn_connection(scope, &handler, &streams, 3, 25);
        write_msg(
            &mut client25,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Output { output: None },
                dmabuf: Some(true),
                cursor: None,
            },
        )
        .unwrap();
        match rx25
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
        {
            Outbound::StreamStarted { response, table } => {
                match response {
                    Response::StreamOutputStarted {
                        format,
                        slots,
                        slot_stride,
                        slot_bytes,
                        ..
                    } => {
                        assert_eq!(
                            format,
                            StreamPixelFormat::Dmabuf {
                                drm_format: 0x3432_5258,
                                modifier: 0,
                            }
                        );
                        assert_eq!(slots, Some(3));
                        assert_eq!(slot_stride, Some(8));
                        assert_eq!(slot_bytes, Some(16));
                    }
                    other => panic!("expected StreamOutputStarted, got {other:?}"),
                }
                assert_eq!(table.fds.len(), 3);
            }
            other => panic!("expected the started-with-fds reply, got {other:?}"),
        }
        drop(client25);
    });
    assert_eq!(
        handler.starts.lock().unwrap().as_slice(),
        &[false, false, true]
    );
}

#[test]
fn stream_started_reply_sends_slot_descriptors_on_the_blob_channel() {
    let (mut server_end, mut client_end) = UnixStream::pair().unwrap();
    client_end
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let response = Response::StreamOutputStarted {
        stream_id: 1,
        width: 2,
        height: 2,
        format: StreamPixelFormat::Dmabuf {
            drm_format: 0x3432_5258,
            modifier: 0,
        },
        slots: Some(3),
        slot_stride: Some(8),
        slot_bytes: Some(16),
    };
    let table = StreamSlotTable {
        stride: 8,
        byte_len: 16,
        fds: (0..3u8).map(test_memfd).collect(),
    };
    write_stream_started(&mut server_end, &response, &table).unwrap();
    match read_msg::<_, Response>(&mut client_end).unwrap() {
        Response::StreamOutputStarted { slots: Some(3), .. } => {}
        other => panic!("expected StreamOutputStarted, got {other:?}"),
    }
    // One descriptor per slot, in slot order, each readable and holding the
    // byte the table was built with.
    for expected in 0..3u8 {
        let fd = crate::blob::receive_fd(&client_end).unwrap();
        use std::io::{Read as _, Seek as _};
        use std::os::fd::FromRawFd as _;
        // SAFETY: `receive_fd` returned a fresh owned descriptor.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        // SCM_RIGHTS shares the sender's file description, offset included.
        file.seek(std::io::SeekFrom::Start(0)).unwrap();
        let mut byte = [0u8; 1];
        file.read_exact(&mut byte).unwrap();
        assert_eq!(byte[0], expected);
    }
}

#[test]
fn slot_frames_cross_the_wire_without_a_blob() {
    let (mut server_end, mut client_end) = UnixStream::pair().unwrap();
    client_end
        .set_read_timeout(Some(std::time::Duration::from_millis(200)))
        .unwrap();
    let handler = StreamHandler::new();
    let scope = LiveScopeBinding {
        connection_id: 1,
        session: tessera_authority::authority::ActorSessionId(1),
        name: None,
        principal: None,
        delegated_subject: None,
        fallback: Scope {
            ops: Some(vec![ActorCapability::StreamOutput]),
            ..Scope::default()
        },
    };
    let lease_deadline = Mutex::new(std::time::Instant::now() + std::time::Duration::from_secs(60));
    let streams = Mutex::new(HashMap::new());
    let payload = StreamFramePayload::Slot(StreamSlotFrame {
        stream_id: 1,
        sequence: 7,
        width: 2,
        height: 2,
        stride: 8,
        format: StreamPixelFormat::Dmabuf {
            drm_format: 0x3432_5258,
            modifier: 0,
        },
        damage: vec![tessera_primitives::Rect::new(0, 0, 2, 2)],
        dropped: 3,
        slot: 2,
        byte_len: 16,
    });
    write_stream_frame(
        &mut server_end,
        payload,
        &handler,
        &scope,
        tessera_protocol::schema::StreamTarget::Output { output: None },
        &lease_deadline,
        &streams,
    )
    .unwrap();
    match read_msg::<_, Event>(&mut client_end).unwrap() {
        Event::StreamFrame {
            sequence,
            dropped,
            byte_len,
            slot,
            ..
        } => {
            assert_eq!((sequence, dropped, byte_len), (7, 3, 16));
            assert_eq!(slot, Some(2));
        }
        other => panic!("expected StreamFrame, got {other:?}"),
    }
    // No blob follows a slot frame: the read times out instead of receiving.
    use std::io::Read as _;
    let mut byte = [0u8; 1];
    let error = client_end.read(&mut byte).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn stream_pacing_requires_a_live_owned_lane_and_v49() {
    for version in [48, 49] {
        let handler = StreamHandler::new();
        let streams = Mutex::new(HashMap::new());
        std::thread::scope(|scope| {
            let (mut client, rx) = spawn_connection(scope, &handler, &streams, 1, version);
            write_msg(
                &mut client,
                &Request::StreamOutputStart {
                    max_fps: None,
                    target: tessera_protocol::schema::StreamTarget::Output { output: None },
                    dmabuf: Some(true),
                    cursor: None,
                },
            )
            .unwrap();
            assert!(matches!(
                rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
                Outbound::StreamStarted { .. }
            ));
            let (mut other, other_rx) = spawn_connection(scope, &handler, &streams, 2, 49);
            let pace = Request::StreamOutputPace {
                stream_id: 1,
                max_fps: 30,
            };
            write_msg(&mut other, &pace).unwrap();
            assert!(matches!(recv_response(&other_rx), Response::Error { .. }));
            write_msg(
                &mut client,
                &Request::StreamOutputPace {
                    stream_id: 1,
                    max_fps: 241,
                },
            )
            .unwrap();
            assert!(matches!(recv_response(&rx), Response::Error { .. }));
            write_msg(&mut client, &pace).unwrap();
            assert_eq!(matches!(recv_response(&rx), Response::Ok), version == 49);
            assert_eq!(
                handler.rates.lock().unwrap().len(),
                usize::from(version == 49)
            );
        });
    }
}

#[test]
fn stream_buffer_release_is_forwarded_only_for_the_owning_connection() {
    let handler = StreamHandler::new();
    let streams = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        let (mut client, rx) = spawn_connection(scope, &handler, &streams, 1, 25);
        write_msg(
            &mut client,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Output { output: None },
                dmabuf: Some(true),
                cursor: None,
            },
        )
        .unwrap();
        match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
            Outbound::StreamStarted { .. } => {}
            other => panic!("expected the started-with-fds reply, got {other:?}"),
        }

        // The owner releases a slot: forwarded and acknowledged.
        write_msg(
            &mut client,
            &Request::StreamBufferRelease {
                stream_id: 1,
                slot: 2,
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::StreamBufferReleased { stream_id, slot } => {
                assert_eq!((stream_id, slot), (1, 2));
            }
            other => panic!("expected StreamBufferReleased, got {other:?}"),
        }

        // Another connection may not release the stream's slots.
        let (mut other, other_rx) = spawn_connection(scope, &handler, &streams, 2, 25);
        write_msg(
            &mut other,
            &Request::StreamBufferRelease {
                stream_id: 1,
                slot: 2,
            },
        )
        .unwrap();
        match recv_response(&other_rx) {
            Response::Error { message } => assert!(message.contains("unknown stream"), "{message}"),
            other => panic!("expected an error, got {other:?}"),
        }
        // An unknown stream id is refused for the owner too.
        write_msg(
            &mut client,
            &Request::StreamBufferRelease {
                stream_id: 99,
                slot: 0,
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Error { message } => assert!(message.contains("unknown stream"), "{message}"),
            other => panic!("expected an error, got {other:?}"),
        }
        drop(other);
        drop(client);
    });
    assert_eq!(handler.releases.lock().unwrap().as_slice(), &[(1, 2)]);
}

#[test]
fn enumerate_outputs_is_query_gated_and_strips_the_rich_fields() {
    let handler = StreamHandler::new();
    let streams = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        let (mut client, rx) = spawn_connection(scope, &handler, &streams, 1, 29);
        // GetOutputs keeps the rich geometry/mode fields.
        write_msg(&mut client, &Request::GetOutputs).unwrap();
        match recv_response(&rx) {
            Response::Outputs { outputs } => {
                assert_eq!(outputs.len(), 2);
                assert!(outputs.iter().all(|output| output.geometry.is_some()));
                assert_eq!(outputs[0].connector, "HDMI-A-1");
                assert!(outputs[0].primary);
                assert_eq!(
                    outputs[0].rect,
                    tessera_primitives::Rect::new(0, 0, 1920, 1080)
                );
            }
            other => panic!("expected Outputs, got {other:?}"),
        }
        // EnumerateOutputs answers with the lean capture-addressing form.
        write_msg(&mut client, &Request::EnumerateOutputs).unwrap();
        match recv_response(&rx) {
            Response::Outputs { outputs } => {
                assert_eq!(outputs.len(), 2);
                for output in &outputs {
                    assert!(output.geometry.is_none(), "lean reply: {output:?}");
                    assert!(output.available_modes.is_none(), "lean reply: {output:?}");
                }
                assert_eq!(outputs[0].connector, "HDMI-A-1");
                assert!(outputs[0].primary);
                assert_eq!(
                    outputs[0].rect,
                    tessera_primitives::Rect::new(0, 0, 1920, 1080)
                );
                assert_eq!(outputs[1].connector, "DP-1");
                assert!(!outputs[1].primary);
                assert_eq!(
                    outputs[1].rect,
                    tessera_primitives::Rect::new(1920, 0, 2560, 1440)
                );
            }
            other => panic!("expected Outputs, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn stream_start_forwards_the_output_selector_and_cursor_mode() {
    let handler = StreamHandler::new();
    let streams = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        let (mut client, rx) = spawn_connection(scope, &handler, &streams, 1, 29);
        write_msg(
            &mut client,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Output {
                    output: Some("HDMI-A-1".into()),
                },
                dmabuf: None,
                cursor: Some(tessera_protocol::schema::StreamCursorMode::Embedded),
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::StreamOutputStarted { stream_id, .. } => assert_eq!(stream_id, 1),
            other => panic!("expected StreamOutputStarted, got {other:?}"),
        }
        // An absent cursor resolves to Hidden before reaching the handler.
        write_msg(
            &mut client,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Output { output: None },
                dmabuf: None,
                cursor: None,
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::StreamOutputStarted { .. } => {}
            other => panic!("expected StreamOutputStarted, got {other:?}"),
        }
        drop(client);
    });
    assert_eq!(
        handler.targets.lock().unwrap().as_slice(),
        &[
            tessera_protocol::schema::StreamTarget::Output {
                output: Some("HDMI-A-1".into()),
            },
            tessera_protocol::schema::StreamTarget::Output { output: None },
        ]
    );
    assert_eq!(
        handler.cursors.lock().unwrap().as_slice(),
        &[
            tessera_protocol::schema::StreamCursorMode::Embedded,
            tessera_protocol::schema::StreamCursorMode::Hidden,
        ]
    );
}

#[test]
fn window_target_may_opt_into_dmabuf_at_version_29() {
    let handler = StreamHandler::new();
    let streams = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        let (mut client, rx) = spawn_connection(scope, &handler, &streams, 1, 29);
        write_msg(
            &mut client,
            &Request::StreamOutputStart {
                max_fps: None,
                target: tessera_protocol::schema::StreamTarget::Window {
                    window: tessera_desktop::window::WindowId(7),
                },
                dmabuf: Some(true),
                cursor: None,
            },
        )
        .unwrap();
        // The dispatcher accepts the combination and forwards the opt-in;
        // falling back to SHM is the runtime's honesty, not the protocol's.
        match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
            Outbound::StreamStarted { .. } => {}
            other => panic!("expected the started-with-fds reply, got {other:?}"),
        }
        drop(client);
    });
    assert_eq!(handler.starts.lock().unwrap().as_slice(), &[true]);
    assert_eq!(
        handler.targets.lock().unwrap().as_slice(),
        &[tessera_protocol::schema::StreamTarget::Window {
            window: tessera_desktop::window::WindowId(7),
        }]
    );
}

#[test]
fn peer_cred_reports_the_kernel_verified_peer_identity() {
    let (server_end, _client) = UnixStream::pair().unwrap();
    let cred = connection::peer_cred(&server_end).expect("SO_PEERCRED succeeds");
    assert_eq!(cred.pid, std::process::id());
    // SAFETY: geteuid cannot fail.
    assert_eq!(cred.uid, unsafe { libc::geteuid() });
}

/// Minimal handler for the built-in scope identity gate (ADR-0128): the
/// `atrium-portal` scope resolves by name, the peer's executable identity and
/// the allowlist are injectable, and refusals are recorded like the
/// production audit path does.
struct ScopeHandler {
    peer_exe: Mutex<Option<PathBuf>>,
    allowed: Vec<PathBuf>,
    refusals: Mutex<Vec<(u64, tessera_protocol::journal::JournalMutation, String)>>,
    lockdown: bool,
    windows: Vec<tessera_desktop::window::Window>,
}

impl ScopeHandler {
    fn new(lockdown: bool) -> Self {
        Self {
            peer_exe: Mutex::new(None),
            allowed: Vec::new(),
            refusals: Mutex::new(Vec::new()),
            lockdown,
            windows: Vec::new(),
        }
    }

    fn with_peer(self, peer_exe: Option<PathBuf>, allowed: Vec<PathBuf>) -> Self {
        *self.peer_exe.lock().unwrap() = peer_exe;
        ScopeHandler {
            allowed,
            peer_exe: self.peer_exe,
            refusals: self.refusals,
            lockdown: self.lockdown,
            windows: self.windows,
        }
    }

    fn with_windows(self, windows: Vec<tessera_desktop::window::Window>) -> Self {
        ScopeHandler { windows, ..self }
    }
}

impl Handler for ScopeHandler {
    fn policy_caps(&self) -> ConnectionCapabilities {
        ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: true,
            interaction_domain: true,
        }
    }
    fn windows(&self) -> Vec<tessera_desktop::window::Window> {
        self.windows.clone()
    }
    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        tessera_desktop::workspace::WorkspaceSnapshot {
            outputs: Vec::new(),
        }
    }
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }
    fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
        tessera_protocol::journal::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }
    fn resolve_scope(&self, name: &str) -> Option<Scope> {
        match name {
            LOCAL_PORTAL_SCOPE => Some(Scope {
                ops: Some(vec![ActorCapability::StreamOutput]),
                ..Scope::default()
            }),
            LOCAL_SETTINGS_SCOPE => Some(Scope {
                ops: Some(vec![ActorCapability::FocusOwnWindow]),
                ..Scope::default()
            }),
            LOCAL_IDLE_SCOPE => Some(Scope {
                ops: Some(vec![ActorCapability::IdleInhibit]),
                ..Scope::default()
            }),
            LOCAL_SHELL_SCOPE => Some(Scope {
                ops: Some(vec![ActorCapability::Focus]),
                ..Scope::default()
            }),
            _ => None,
        }
    }
    fn peer_executable(&self, _pid: u32) -> Option<PathBuf> {
        self.peer_exe.lock().unwrap().clone()
    }
    fn builtin_scope_permitted(&self, _name: &str, peer_exe: Option<&std::path::Path>) -> bool {
        peer_exe.is_some_and(|peer_exe| self.allowed.iter().any(|entry| entry == peer_exe))
    }
    fn window_owned_by_peer(
        &self,
        _peer_pid: u32,
        window: tessera_desktop::window::WindowId,
    ) -> bool {
        self.windows.iter().any(|candidate| {
            candidate.id == window
                && candidate.app_id.as_deref() == Some(tessera_desktop::app::settings_app::APP_ID)
        })
    }
    fn lockdown(&self) -> bool {
        self.lockdown
    }
    fn audit_refusal(
        &self,
        conn_id: u64,
        _subject: Option<&str>,
        mutation: tessera_protocol::journal::JournalMutation,
        reason: String,
    ) {
        self.refusals
            .lock()
            .unwrap()
            .push((conn_id, mutation, reason));
    }
    fn command(&self, _conn_id: u64, _subject: Option<&str>, _cmd: Command) -> Result<(), String> {
        Ok(())
    }
    fn simulate_user_activity(&self, _conn_id: u64) -> Result<(), String> {
        Ok(())
    }
}

fn scope_hello(scope_name: Option<&str>) -> Request {
    Request::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: true,
            interaction_domain: true,
        },
        scope: scope_name.map(str::to_owned),
        lease: Some(tessera_protocol::schema::LeaseRequest { ttl_ms: 60_000 }),
        agent: None,
        delegated_subject: None,
    }
}

/// Drive one connection's handshake on a scoped thread and return the first
/// protocol response it produced (Hello on success, Error on refusal).
fn handshake<'scope, 'env, H: Handler>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    handler: &'env H,
    conn_id: u64,
    hello: Request,
) -> Response
where
    'env: 'scope,
{
    let (server_end, mut client) = UnixStream::pair().unwrap();
    let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    let subs = Mutex::new(HashMap::new());
    let journal_subs = Mutex::new(HashMap::new());
    let streams = Mutex::new(HashMap::new());
    let next_sub = AtomicU64::new(0);
    let next_lease = AtomicU64::new(1);
    scope.spawn(move || {
        let mut read = server_end.try_clone().unwrap();
        let shutdown = Arc::new(server_end);
        let wake = RequestWake::default();
        drive_read_loop(
            &mut read,
            &tx,
            handler,
            &subs,
            &journal_subs,
            &streams,
            &next_sub,
            &next_lease,
            &shutdown,
            &wake,
            conn_id,
            std::process::id(),
        )
    });
    write_msg(&mut client, &hello).unwrap();
    recv_response(&rx)
}

#[test]
fn builtin_scope_resolves_for_an_allowlisted_peer_executable() {
    let portal = PathBuf::from("/usr/bin/xdg-desktop-portal-atrium");
    let handler = ScopeHandler::new(false).with_peer(Some(portal.clone()), vec![portal]);
    std::thread::scope(|scope| {
        match handshake(scope, &handler, 1, scope_hello(Some(LOCAL_PORTAL_SCOPE))) {
            Response::Hello { caps, scope, .. } => {
                assert!(caps.control);
                assert!(
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::StreamOutput))
                );
            }
            other => panic!("expected Hello, got {other:?}"),
        }
    });
    assert!(handler.refusals.lock().unwrap().is_empty());
}

#[test]
fn builtin_scope_claim_is_refused_for_a_foreign_executable() {
    let handler = ScopeHandler::new(false).with_peer(
        Some(PathBuf::from("/usr/bin/not-the-portal")),
        vec![PathBuf::from("/usr/bin/xdg-desktop-portal-atrium")],
    );
    std::thread::scope(|scope| {
        match handshake(scope, &handler, 7, scope_hello(Some(LOCAL_PORTAL_SCOPE))) {
            Response::Error { message } => assert_eq!(
                message,
                "scope 'atrium-portal' is not available to this process"
            ),
            other => panic!("expected Error, got {other:?}"),
        }
    });
    let refusals = handler.refusals.lock().unwrap();
    assert_eq!(refusals.len(), 1);
    match &refusals[0] {
        (7, tessera_protocol::journal::JournalMutation::ScopeClaim { scope }, reason) => {
            assert_eq!(scope, "atrium-portal");
            assert_eq!(
                reason,
                "scope 'atrium-portal' is not available to this process"
            );
        }
        other => panic!("expected a ScopeClaim refusal, got {other:?}"),
    }
}

#[test]
fn builtin_scope_claim_fails_closed_when_the_peer_is_unidentifiable() {
    let handler = ScopeHandler::new(false).with_peer(
        None,
        vec![PathBuf::from("/usr/bin/xdg-desktop-portal-atrium")],
    );
    std::thread::scope(|scope| {
        match handshake(scope, &handler, 1, scope_hello(Some(LOCAL_PORTAL_SCOPE))) {
            Response::Error { message } => {
                assert!(
                    message.contains("is not available to this process"),
                    "{message}"
                )
            }
            other => panic!("expected Error, got {other:?}"),
        }
    });
    assert_eq!(handler.refusals.lock().unwrap().len(), 1);
}

#[test]
fn lockdown_exemption_requires_peer_identity_not_just_the_scope_name() {
    // Under lockdown, a built-in scope claim from a foreign executable is
    // refused outright: the name alone no longer buys the exemption (nor
    // anything else).
    let foreign = ScopeHandler::new(true).with_peer(
        Some(PathBuf::from("/tmp/claimant")),
        vec![PathBuf::from("/usr/bin/xdg-desktop-portal-atrium")],
    );
    std::thread::scope(|scope| {
        match handshake(scope, &foreign, 1, scope_hello(Some(LOCAL_PORTAL_SCOPE))) {
            Response::Error { message } => {
                assert!(
                    message.contains("is not available to this process"),
                    "{message}"
                )
            }
            other => panic!("expected Error, got {other:?}"),
        }
    });

    // The real platform component keeps its privileged capabilities under
    // lockdown: the exemption rides on the verified identity.
    let portal = PathBuf::from("/usr/bin/xdg-desktop-portal-atrium");
    let genuine = ScopeHandler::new(true).with_peer(Some(portal.clone()), vec![portal]);
    std::thread::scope(|scope| {
        match handshake(scope, &genuine, 1, scope_hello(Some(LOCAL_PORTAL_SCOPE))) {
            Response::Hello { caps, .. } => {
                assert!(caps.control);
                assert!(caps.session);
            }
            other => panic!("expected Hello, got {other:?}"),
        }
    });

    // An anonymous connection under lockdown is still stripped, unchanged.
    let anonymous = ScopeHandler::new(true);
    std::thread::scope(
        |scope| match handshake(scope, &anonymous, 1, scope_hello(None)) {
            Response::Hello { caps, .. } => {
                assert!(caps.query);
                assert!(!caps.control);
                assert!(!caps.input);
                assert!(!caps.session);
            }
            other => panic!("expected Hello, got {other:?}"),
        },
    );
    assert!(anonymous.refusals.lock().unwrap().is_empty());
}

#[test]
fn the_default_identity_hooks_keep_scope_resolution_name_only() {
    // Embedders that do not override the hooks (the Handler default
    // permits every peer) keep the pre-ADR-0128 name-only behavior; the
    // compositor overrides both.
    struct NameOnlyHandler;
    impl Handler for NameOnlyHandler {
        fn windows(&self) -> Vec<tessera_desktop::window::Window> {
            Vec::new()
        }
        fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
            tessera_desktop::workspace::WorkspaceSnapshot {
                outputs: Vec::new(),
            }
        }
        fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
            Vec::new()
        }
        fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
            tessera_protocol::journal::JournalSnapshot {
                entries: Vec::new(),
                oldest_seq: 0,
                latest_seq: 0,
            }
        }
        fn resolve_scope(&self, name: &str) -> Option<Scope> {
            (name == LOCAL_PORTAL_SCOPE).then(|| Scope {
                ops: Some(vec![ActorCapability::StreamOutput]),
                ..Scope::default()
            })
        }
        fn command(
            &self,
            _conn_id: u64,
            _subject: Option<&str>,
            _cmd: Command,
        ) -> Result<(), String> {
            Ok(())
        }
    }
    let handler = NameOnlyHandler;
    std::thread::scope(|scope| {
        match handshake(scope, &handler, 1, scope_hello(Some(LOCAL_PORTAL_SCOPE))) {
            Response::Hello { .. } => {}
            other => panic!("expected Hello, got {other:?}"),
        }
    });
}

#[test]
fn the_settings_scope_only_focuses_its_own_window() {
    // Under lockdown an anonymous connection loses `session`; the Settings
    // scope, claimed by an allowlisted executable, keeps it for settings
    // transactions. Scopes do not gate session commands, so the dispatcher
    // refuses `Quit` by scope name. The sole exception is focusing a window
    // Settings owns: a second invocation hands over its page and must be able
    // to raise the running window.
    let settings = PathBuf::from("/usr/bin/tessera-settings");
    let own = tessera_desktop::window::Window {
        id: tessera_desktop::window::WindowId(9),
        app_id: Some(tessera_desktop::app::settings_app::APP_ID.to_owned()),
        ..tessera_desktop::window::Window::default()
    };
    let handler = ScopeHandler::new(true)
        .with_peer(Some(settings.clone()), vec![settings])
        .with_windows(vec![own]);
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                3,
                std::process::id(),
            )
        });
        let hello = Request::Hello {
            version: PROTOCOL_VERSION,
            caps: ConnectionCapabilities {
                query: true,
                session: true,
                ..ConnectionCapabilities::default()
            },
            scope: Some(LOCAL_SETTINGS_SCOPE.to_owned()),
            lease: Some(tessera_protocol::schema::LeaseRequest { ttl_ms: 60_000 }),
            agent: None,
            delegated_subject: None,
        };
        write_msg(&mut client, &hello).unwrap();
        match recv_response(&rx) {
            Response::Hello { caps, .. } => {
                assert!(caps.session, "lockdown keeps a built-in scope's session");
                assert!(!caps.control);
            }
            other => panic!("expected Hello, got {other:?}"),
        }
        write_msg(
            &mut client,
            &Request::Do {
                cmd: Command::Focus {
                    id: tessera_desktop::window::WindowId(9),
                    reveal: true,
                },
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Ok => {}
            other => panic!("focusing Settings' own window must pass, got {other:?}"),
        }
        write_msg(
            &mut client,
            &Request::Do {
                cmd: Command::Focus {
                    id: tessera_desktop::window::WindowId(7),
                    reveal: true,
                },
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Error { message } => {
                assert!(message.starts_with("out of scope"), "{message}")
            }
            other => panic!("focusing another application must be refused, got {other:?}"),
        }
        write_msg(&mut client, &Request::Do { cmd: Command::Quit }).unwrap();
        match recv_response(&rx) {
            Response::Error { message } => {
                assert!(message.starts_with("out of scope"), "{message}")
            }
            other => panic!("Quit must be refused, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn simulate_user_activity_requires_idle_inhibit_scope() {
    let idle_bin = PathBuf::from("/usr/bin/tessera-idle");
    let handler = ScopeHandler::new(true).with_peer(Some(idle_bin.clone()), vec![idle_bin]);
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                4,
                std::process::id(),
            )
        });
        write_msg(&mut client, &scope_hello(Some(LOCAL_IDLE_SCOPE))).unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        write_msg(&mut client, &Request::SimulateUserActivity).unwrap();
        assert!(matches!(
            recv_response(&rx),
            Response::UserActivitySimulated
        ));
        drop(client);
    });

    // A scope without ActorCapability::IdleInhibit (e.g. portal scope here) is refused.
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                5,
                std::process::id(),
            )
        });
        write_msg(&mut client, &scope_hello(Some(LOCAL_PORTAL_SCOPE))).unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        write_msg(&mut client, &Request::SimulateUserActivity).unwrap();
        match recv_response(&rx) {
            Response::Error { message } => assert_eq!(message, "out of scope"),
            other => panic!("expected out of scope, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn get_frame_stats_requires_query_capability_and_returns_snapshot() {
    struct FrameStatsHandler {
        allow_query: bool,
    }
    impl Handler for FrameStatsHandler {
        fn policy_caps(&self) -> ConnectionCapabilities {
            ConnectionCapabilities {
                query: self.allow_query,
                control: false,
                input: false,
                session: false,
                interaction_domain: false,
            }
        }
        fn windows(&self) -> Vec<tessera_desktop::window::Window> {
            Vec::new()
        }
        fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
            tessera_desktop::workspace::WorkspaceSnapshot {
                outputs: Vec::new(),
            }
        }
        fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
            Vec::new()
        }
        fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
            tessera_protocol::journal::JournalSnapshot {
                entries: Vec::new(),
                oldest_seq: 0,
                latest_seq: 0,
            }
        }
        fn command(
            &self,
            _conn_id: u64,
            _subject: Option<&str>,
            _cmd: Command,
        ) -> Result<(), String> {
            Ok(())
        }
        fn agent_lookup(&self, credential: &str) -> Option<AgentIdentity> {
            (credential == "no-observe-cred").then(|| AgentIdentity {
                principal: tessera_authority::authority::ActorPrincipal::new("test-agent")
                    .expect("valid principal"),
                pregranted: Vec::new(),
                gated: Vec::new(),
            })
        }
        fn resolve_scope(&self, name: &str) -> Option<Scope> {
            (name == "observe-system").then(|| Scope {
                ops: Some(vec![ActorCapability::ObserveSystem]),
                ..Scope::default()
            })
        }
        fn frame_stats(&self) -> tessera_protocol::FrameStatsSnapshot {
            tessera_protocol::FrameStatsSnapshot {
                compositor_pid: 9999,
                total_frames: 42,
                window_frames: 42,
                last_path: "direct_scanout".into(),
                ..Default::default()
            }
        }
    }

    let handler = FrameStatsHandler { allow_query: true };

    // With query capability: returns the handler's FrameStatsSnapshot.
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                10,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: ConnectionCapabilities {
                    query: true,
                    ..Default::default()
                },
                scope: Some("observe-system".into()),
                lease: None,
                agent: None,
                delegated_subject: None,
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        write_msg(&mut client, &Request::GetFrameStats).unwrap();
        match recv_response(&rx) {
            Response::FrameStats { snapshot } => {
                assert_eq!(snapshot.compositor_pid, 9999);
                assert_eq!(snapshot.total_frames, 42);
                assert_eq!(snapshot.last_path, "direct_scanout");
            }
            other => panic!("expected FrameStats, got {other:?}"),
        }
        drop(client);
    });

    // With a scope lacking ActorCapability::ObserveSystem: rejected.
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                11,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: ConnectionCapabilities {
                    query: true,
                    control: false,
                    input: false,
                    session: false,
                    interaction_domain: false,
                },
                scope: None,
                lease: None,
                agent: Some(tessera_protocol::AgentHello {
                    credential: Some("no-observe-cred".into()),
                    label: None,
                    requested: Vec::new(),
                }),
                delegated_subject: None,
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        write_msg(&mut client, &Request::GetFrameStats).unwrap();
        match recv_response(&rx) {
            Response::Error { message } => {
                assert!(message.contains("query capability"), "got: {message}");
            }
            other => panic!("expected Error, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn coarse_events_newer_than_a_subscription_are_withheld() {
    let server = bare_server();
    let (old_tx, old_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    let (new_tx, new_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
    {
        let mut subs = server.subs.lock().unwrap();
        subs.insert(
            1,
            SubscriptionLane {
                tx: old_tx,
                shutdown: None,
                filter: None,
                topics: None,
                version: 36,
            },
        );
        subs.insert(
            2,
            SubscriptionLane {
                tx: new_tx,
                shutdown: None,
                filter: None,
                topics: None,
                version: 37,
            },
        );
    }
    server.broadcast(Event::NotificationsChanged { revision: 4 });
    server.broadcast(Event::WorkspaceChanged);
    // The version-36 lane is kept, skips the event it cannot decode, and
    // still receives the next one.
    assert!(matches!(
        old_rx.try_recv(),
        Ok(Outbound::Event(Event::WorkspaceChanged))
    ));
    assert!(matches!(
        new_rx.try_recv(),
        Ok(Outbound::Event(Event::NotificationsChanged { revision: 4 }))
    ));
    assert_eq!(server.subs.lock().unwrap().len(), 2);
}

#[test]
fn the_shell_scope_permits_its_operations_and_no_session_command() {
    let shell = PathBuf::from("/usr/bin/tessera-shell");
    let handler = ScopeHandler::new(true).with_peer(Some(shell.clone()), vec![shell]);
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                3,
                std::process::id(),
            )
        });
        write_msg(&mut client, &scope_hello(Some(LOCAL_SHELL_SCOPE))).unwrap();
        match recv_response(&rx) {
            Response::Hello { caps, .. } => {
                assert!(caps.control && caps.session, "{caps:?}");
            }
            other => panic!("expected Hello, got {other:?}"),
        }
        write_msg(
            &mut client,
            &Request::Do {
                cmd: Command::Focus {
                    id: tessera_desktop::window::WindowId(3),
                    reveal: true,
                },
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Ok));
        write_msg(&mut client, &Request::Do { cmd: Command::Quit }).unwrap();
        match recv_response(&rx) {
            Response::Error { message } => {
                assert!(message.starts_with("out of scope"), "{message}")
            }
            other => panic!("Quit must be refused, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn the_shell_scope_requires_the_shell_executable() {
    let impostor = PathBuf::from("/home/user/bin/tessera-shell");
    let installed = PathBuf::from("/usr/bin/tessera-shell");
    let handler = ScopeHandler::new(true).with_peer(Some(impostor), vec![installed]);
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                3,
                std::process::id(),
            )
        });
        write_msg(&mut client, &scope_hello(Some(LOCAL_SHELL_SCOPE))).unwrap();
        match recv_response(&rx) {
            Response::Error { message } => {
                assert!(
                    message.contains("not available to this process"),
                    "{message}"
                )
            }
            other => panic!("an unlisted executable must not claim the shell scope, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn get_all_windows_returns_workspace_global_set() {
    use tessera_desktop::window::{Window, WindowId};

    struct MultiWorkspaceHandler {
        visible: Vec<Window>,
        all: Vec<Window>,
    }
    impl Handler for MultiWorkspaceHandler {
        fn windows(&self) -> Vec<Window> {
            self.visible.clone()
        }
        fn all_windows(&self) -> Vec<Window> {
            self.all.clone()
        }
        fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
            tessera_desktop::workspace::WorkspaceSnapshot {
                outputs: Vec::new(),
            }
        }
        fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
            Vec::new()
        }
        fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
            tessera_protocol::journal::JournalSnapshot {
                entries: Vec::new(),
                oldest_seq: 0,
                latest_seq: 0,
            }
        }
        fn resolve_scope(&self, name: &str) -> Option<Scope> {
            (name == "observe-windows").then(|| Scope {
                ops: Some(vec![ActorCapability::ObserveWindows]),
                ..Scope::default()
            })
        }
        fn command(
            &self,
            _conn_id: u64,
            _subject: Option<&str>,
            _cmd: Command,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    let make_win = |id: u64, app_id: &str| {
        let mut w = Window::new(WindowId(id));
        w.app_id = Some(app_id.to_owned());
        w
    };
    let handler = MultiWorkspaceHandler {
        visible: vec![make_win(1, "foot")],
        all: vec![make_win(1, "foot"), make_win(2, "firefox")],
    };

    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                11,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: ConnectionCapabilities::QUERY,
                scope: Some("observe-windows".into()),
                lease: None,
                agent: None,
                delegated_subject: None,
            },
        )
        .unwrap();
        let _ = recv_response(&rx);

        write_msg(&mut client, &Request::GetWindows).unwrap();
        match recv_response(&rx) {
            Response::Windows { windows } => {
                assert_eq!(windows.len(), 1);
                assert_eq!(windows[0].id, WindowId(1));
            }
            other => panic!("expected visible Windows, got {other:?}"),
        }

        write_msg(&mut client, &Request::GetAllWindows).unwrap();
        match recv_response(&rx) {
            Response::Windows { windows } => {
                assert_eq!(windows.len(), 2);
                assert_eq!(windows[0].id, WindowId(1));
                assert_eq!(windows[1].id, WindowId(2));
            }
            other => panic!("expected global Windows, got {other:?}"),
        }
        drop(client);
    });
}

struct ComputerUseTestHandler {
    act_calls: AtomicU64,
    scope: Scope,
}

impl Handler for ComputerUseTestHandler {
    fn desktop_generation(&self, connection: u64, principal: &str) -> Option<u64> {
        (connection == 9 && principal == "prin_desktop").then_some(2)
    }

    fn policy_caps(&self) -> ConnectionCapabilities {
        ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: false,
            interaction_domain: true,
        }
    }
    fn windows(&self) -> Vec<tessera_desktop::window::Window> {
        Vec::new()
    }
    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        tessera_desktop::workspace::WorkspaceModel::new().snapshot()
    }
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }
    fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
        tessera_protocol::journal::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }
    fn command(&self, _conn_id: u64, _subject: Option<&str>, _cmd: Command) -> Result<(), String> {
        Ok(())
    }
    fn resolve_scope(&self, name: &str) -> Option<Scope> {
        (name == "cu-test").then(|| self.scope.clone())
    }
    fn actor_view_current(
        &self,
        _principal: Option<&tessera_authority::authority::ActorPrincipal>,
        _domain: tessera_authority::interaction_domain::InteractionDomainId,
        _cursor: &str,
    ) -> bool {
        true
    }
    fn act_in_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        intent: ActorActionIntent,
    ) -> ActInInteractionDomainOutcome {
        let n = self.act_calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            ActInInteractionDomainOutcome::Refused {
                action_id: Some(11),
                refusal: tessera_protocol::ActorActionRefusal::OccludedOrPopupChanged,
            }
        } else {
            ActInInteractionDomainOutcome::Uncertain {
                action_id: 12,
                applied_count: 1,
                reason: format!(
                    "disconnected mid-batch on window {}",
                    intent.target_window.0
                ),
            }
        }
    }
    fn lookup_actor_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        _interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        key: tessera_protocol::ActorActionKey,
    ) -> Result<tessera_protocol::ActionDisposition, String> {
        Ok(tessera_protocol::ActionDisposition::Uncertain {
            applied_count: 1,
            reason: format!("action {} partial", key.action_id),
        })
    }
    fn wait_for_interaction_domain_change(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        _interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        _after_cursor: String,
        predicate: tessera_protocol::ActorWaitPredicate,
        _timeout_ms: u64,
    ) -> Result<tessera_protocol::ActorWaitOutcome, String> {
        let fact = match predicate {
            tessera_protocol::ActorWaitPredicate::WindowOpened => {
                tessera_protocol::ActorChangeFact::ToplevelJoinedGroup {
                    group: tessera_authority::interaction_domain::InteractionGroupId(1),
                    window: tessera_desktop::window::WindowId(5),
                }
            }
            tessera_protocol::ActorWaitPredicate::WindowClosed { window } => {
                tessera_protocol::ActorChangeFact::WindowClosed { window }
            }
            tessera_protocol::ActorWaitPredicate::ToplevelJoinedGroup { group } => {
                tessera_protocol::ActorChangeFact::ToplevelJoinedGroup {
                    group,
                    window: tessera_desktop::window::WindowId(5),
                }
            }
            tessera_protocol::ActorWaitPredicate::WindowRegionUpdated { window, region } => {
                tessera_protocol::ActorChangeFact::WindowRegionUpdated { window, region }
            }
        };
        Ok(tessera_protocol::ActorWaitOutcome::Matched {
            fact,
            view_cursor: "v1:1:2:_local:7".into(),
        })
    }
}

#[test]
fn window_views_keep_only_permitted_durable_parent_ids() {
    use tessera_desktop::window::{Window, WindowId};
    let child = Window {
        id: WindowId(2),
        parent: Some(0x1234),
        parent_id: Some(WindowId(1)),
        ..Window::default()
    };
    let mut value = serde_json::to_value(&child).unwrap();
    assert!(value.get("parent").is_none());
    value["parent"] = serde_json::json!(999);
    assert!(
        serde_json::from_value::<Window>(value)
            .unwrap()
            .parent
            .is_none()
    );
    let limited = Scope {
        windows: Some(vec![child.id]),
        ..Scope::default()
    };
    assert!(
        filter_windows(vec![child.clone()], &limited)[0]
            .parent_id
            .is_none()
    );
    assert_eq!(
        filter_windows(vec![child], &Scope::default())[0].parent_id,
        Some(WindowId(1))
    );
}

#[test]
fn transactions_cannot_borrow_control_from_an_input_lease() {
    let handler = ComputerUseTestHandler {
        act_calls: AtomicU64::new(0),
        scope: Scope {
            ops: Some(vec![ActorCapability::Minimize]),
            ..Scope::default()
        },
    };
    std::thread::scope(|scope| {
        let (server, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        scope.spawn(move || {
            let mut read = server.try_clone().unwrap();
            drive_read_loop(
                &mut read,
                &tx,
                &handler,
                &Mutex::default(),
                &Mutex::default(),
                &Mutex::default(),
                &AtomicU64::new(0),
                &AtomicU64::new(1),
                &Arc::new(server),
                &RequestWake::default(),
                9,
                std::process::id(),
            )
        });
        let mut hello = scope_hello(Some("cu-test"));
        if let Request::Hello { caps, .. } = &mut hello {
            caps.control = false;
        }
        write_msg(&mut client, &hello).unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));
        let op = TransactOp::Minimize {
            id: tessera_desktop::window::WindowId(2),
        };
        for request in [
            Request::Do { cmd: op.command() },
            Request::Transact {
                ops: vec![op],
                expected_interaction_domain_revision: None,
                expected_journal_seq: None,
            },
        ] {
            write_msg(&mut client, &request).unwrap();
            assert!(
                matches!(recv_response(&rx),Response::Error{message} if message.contains("capability not granted"))
            );
        }
    });
}

#[test]
fn older_clients_are_rejected_before_mutation_on_new_computer_use_ops() {
    use tessera_authority::interaction_domain::InteractionDomainId;
    use tessera_protocol::{ActorCoordinateSpace, ActorInputAction, ObservationToken};
    let handler = ComputerUseTestHandler {
        act_calls: AtomicU64::new(0),
        scope: Scope {
            ops: Some(vec![
                ActorCapability::ObserveInteractionDomain,
                ActorCapability::CaptureInteractionDomain,
                ActorCapability::InjectInteractionDomainInput,
            ]),
            ..Scope::default()
        },
    };
    for version in [39, 40] {
        std::thread::scope(|scope| {
            let (server_end, mut client) = UnixStream::pair().unwrap();
            let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
            let handler = &handler;
            scope.spawn(move || {
                let subs = Mutex::new(HashMap::new());
                let journal_subs = Mutex::new(HashMap::new());
                let streams = Mutex::new(HashMap::new());
                let next_sub = AtomicU64::new(0);
                let next_lease = AtomicU64::new(1);
                let mut read = server_end.try_clone().unwrap();
                let shutdown = Arc::new(server_end);
                let wake = RequestWake::default();
                drive_read_loop(
                    &mut read,
                    &tx,
                    handler,
                    &subs,
                    &journal_subs,
                    &streams,
                    &next_sub,
                    &next_lease,
                    &shutdown,
                    &wake,
                    9,
                    std::process::id(),
                )
            });

            write_msg(
                &mut client,
                &Request::Hello {
                    version,
                    caps: handler.policy_caps(),
                    scope: Some("cu-test".into()),
                    lease: Some(tessera_protocol::LeaseRequest::default()),
                    agent: None,
                    delegated_subject: None,
                },
            )
            .unwrap();
            match recv_response(&rx) {
                Response::Hello {
                    version: negotiated,
                    ..
                } => assert_eq!(negotiated, version),
                other => panic!("expected Hello, got {other:?}"),
            }

            let domain = InteractionDomainId(2);
            let reqs = if version == 40 {
                vec![
                    Request::Do {
                        cmd: Command::LaunchInInteractionDomain {
                            interaction_domain: domain,
                            desktop_id: "editor.desktop".into(),
                            background_workspace: true,
                        },
                    },
                    Request::ActInInteractionDomain {
                        intent: ActorActionIntent {
                            interaction_domain: domain,
                            target_window: tessera_desktop::window::WindowId(1),
                            observation: ObservationToken("a".repeat(64)),
                            coordinate_space: ActorCoordinateSpace::WorkspaceLocal,
                            actions: vec![ActorInputAction::KeyPress { code: 30 }],
                        },
                    },
                    Request::WaitForInteractionDomainChange {
                        interaction_domain: domain,
                        after_cursor: "v1:1:2:_local:0".into(),
                        predicate: tessera_protocol::ActorWaitPredicate::WindowOpened,
                        timeout_ms: 100,
                    },
                ]
            } else {
                vec![
                    Request::ObserveInteractionDomain {
                        interaction_domain: domain,
                    },
                    Request::CaptureInteractionDomain {
                        interaction_domain: domain,
                        region: None,
                    },
                    Request::ActInInteractionDomain {
                        intent: ActorActionIntent {
                            interaction_domain: domain,
                            target_window: tessera_desktop::window::WindowId(1),
                            observation: ObservationToken("a".repeat(64)),
                            coordinate_space: ActorCoordinateSpace::WindowLocal,
                            actions: vec![ActorInputAction::KeyPress { code: 30 }],
                        },
                    },
                    Request::LookupActorAction {
                        interaction_domain: domain,
                        key: tessera_protocol::ActorActionKey {
                            compositor_lifetime: 42,
                            action_id: 1,
                        },
                    },
                    Request::WaitForInteractionDomainChange {
                        interaction_domain: domain,
                        after_cursor: "v1:1:2:_local:0".into(),
                        predicate: tessera_protocol::ActorWaitPredicate::WindowClosed {
                            window: tessera_desktop::window::WindowId(1),
                        },
                        timeout_ms: 100,
                    },
                ]
            };
            for req in reqs {
                write_msg(&mut client, &req).unwrap();
                match recv_response(&rx) {
                    Response::Error { message } => {
                        assert!(
                            message.contains(if version == 40 {
                                "protocol v41"
                            } else {
                                "unsupported computer-use contract"
                            }),
                            "unexpected message: {message}"
                        );
                    }
                    other => panic!("expected unsupported-contract Error, got {other:?}"),
                }
            }
            assert_eq!(
                handler.act_calls.load(Ordering::SeqCst),
                0,
                "older client must fail before reaching act handler"
            );
            drop(client);
        });
    }
}

#[test]
fn v40_typed_refusal_uncertain_lookup_and_wait_pixel_grant_enforced() {
    use tessera_authority::interaction_domain::InteractionDomainId;
    use tessera_protocol::{ActorCoordinateSpace, ActorInputAction, ObservationToken};
    // Grant ObserveInteractionDomain + InjectInteractionDomainInput, but NOT CaptureInteractionDomain.
    let handler = ComputerUseTestHandler {
        act_calls: AtomicU64::new(0),
        scope: Scope {
            ops: Some(vec![
                ActorCapability::ObserveInteractionDomain,
                ActorCapability::InjectInteractionDomainInput,
            ]),
            ..Scope::default()
        },
    };
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                10,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: handler.policy_caps(),
                scope: Some("cu-test".into()),
                lease: Some(tessera_protocol::LeaseRequest::default()),
                agent: None,
                delegated_subject: None,
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Hello { version, .. } => assert_eq!(version, PROTOCOL_VERSION),
            other => panic!("expected Hello, got {other:?}"),
        }

        let domain = InteractionDomainId(2);
        let intent = ActorActionIntent {
            interaction_domain: domain,
            target_window: tessera_desktop::window::WindowId(1),
            observation: ObservationToken("b".repeat(64)),
            coordinate_space: ActorCoordinateSpace::WindowLocal,
            actions: vec![ActorInputAction::KeyPress { code: 30 }],
        };

        // 1st act -> typed Refused.
        write_msg(
            &mut client,
            &Request::ActInInteractionDomain {
                intent: intent.clone(),
            },
        )
        .unwrap();
        assert!(matches!(
            recv_response(&rx),
            Response::ActorActionRefused {
                action_id: Some(11),
                refusal: tessera_protocol::ActorActionRefusal::OccludedOrPopupChanged
            }
        ));

        // 2nd act -> typed Uncertain (partial delivery, never masquerades as Refused).
        write_msg(&mut client, &Request::ActInInteractionDomain { intent }).unwrap();
        assert!(matches!(
            recv_response(&rx),
            Response::ActorActionUncertain {
                action_id: 12,
                applied_count: 1,
                ..
            }
        ));

        // Lookup -> recovers Uncertain disposition.
        write_msg(
            &mut client,
            &Request::LookupActorAction {
                interaction_domain: domain,
                key: tessera_protocol::ActorActionKey {
                    compositor_lifetime: 42,
                    action_id: 12,
                },
            },
        )
        .unwrap();
        assert!(matches!(
            recv_response(&rx),
            Response::ActorActionDisposition {
                disposition: tessera_protocol::ActionDisposition::Uncertain {
                    applied_count: 1,
                    ..
                }
            }
        ));

        // Wait on WindowRegionUpdated without CaptureInteractionDomain -> denied (ADR-0301).
        write_msg(
            &mut client,
            &Request::WaitForInteractionDomainChange {
                interaction_domain: domain,
                after_cursor: "v1:1:2:_local:0".into(),
                predicate: tessera_protocol::ActorWaitPredicate::WindowRegionUpdated {
                    window: tessera_desktop::window::WindowId(1),
                    region: tessera_primitives::Rect::new(0, 0, 10, 10),
                },
                timeout_ms: 100,
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Error { message } => assert_eq!(message, "out of scope"),
            other => panic!("expected out of scope without pixel grant, got {other:?}"),
        }

        // Wait on WindowClosed without pixel grant -> permitted.
        write_msg(
            &mut client,
            &Request::WaitForInteractionDomainChange {
                interaction_domain: domain,
                after_cursor: "v1:1:2:_local:0".into(),
                predicate: tessera_protocol::ActorWaitPredicate::WindowClosed {
                    window: tessera_desktop::window::WindowId(1),
                },
                timeout_ms: 100,
            },
        )
        .unwrap();
        let Outbound::ActorWait(delivery) =
            rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
        else {
            panic!("wait must pass through the delivery check");
        };
        assert!(matches!(
            delivery.response(handler),
            Response::InteractionDomainChangeWaited {
                outcome: tessera_protocol::ActorWaitOutcome::Matched {
                    fact: tessera_protocol::ActorChangeFact::WindowClosed { .. },
                    ..
                }
            }
        ));
        drop(client);
    });
}

#[test]
fn delegated_broker_attenuation_persists_across_live_scope_resolution() {
    struct DelegatedHandler;
    impl Handler for DelegatedHandler {
        fn policy_caps(&self) -> ConnectionCapabilities {
            ConnectionCapabilities {
                query: true,
                control: true,
                input: false,
                session: false,
                interaction_domain: false,
            }
        }
        fn windows(&self) -> Vec<tessera_desktop::window::Window> {
            Vec::new()
        }
        fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
            tessera_desktop::workspace::WorkspaceSnapshot {
                outputs: Vec::new(),
            }
        }
        fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
            Vec::new()
        }
        fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
            tessera_protocol::journal::JournalSnapshot {
                entries: Vec::new(),
                oldest_seq: 0,
                latest_seq: 0,
            }
        }
        fn resolve_scope(&self, name: &str) -> Option<Scope> {
            (name == LOCAL_PORTAL_SCOPE).then(|| Scope {
                ops: Some(vec![
                    ActorCapability::Notify,
                    ActorCapability::CaptureOutput,
                ]),
                ..Scope::default()
            })
        }
        fn attenuate_delegated_scope(
            &self,
            broker: Scope,
            subject: &tessera_protocol::AppIdentity,
        ) -> Scope {
            // Firefox is only allowed Notify, never CaptureOutput.
            let allowed = if subject.app_id == "org.mozilla.firefox" {
                vec![ActorCapability::Notify]
            } else {
                Vec::new()
            };
            let ops = broker
                .ops
                .unwrap_or_default()
                .into_iter()
                .filter(|cap| allowed.contains(cap))
                .collect();
            Scope {
                ops: Some(ops),
                ..broker
            }
        }
        fn command(
            &self,
            _conn_id: u64,
            _subject: Option<&str>,
            _cmd: Command,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    let handler = DelegatedHandler;
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                40,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: handler.policy_caps(),
                scope: Some(LOCAL_PORTAL_SCOPE.to_owned()),
                lease: Some(tessera_protocol::LeaseRequest::default()),
                agent: None,
                delegated_subject: Some(
                    tessera_protocol::AppIdentity::new("org.mozilla.firefox").unwrap(),
                ),
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Hello { scope, .. } => {
                assert_eq!(scope.ops, Some(vec![ActorCapability::Notify]));
            }
            other => panic!("expected attenuated Hello, got {other:?}"),
        }

        // Notify is in the broker ∩ subject intersection -> permitted.
        write_msg(
            &mut client,
            &Request::Do {
                cmd: Command::Notify {
                    summary: "hi".into(),
                    body: String::new(),
                    app_id: Some("org.mozilla.firefox".into()),
                    external_id: None,
                },
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Ok));

        // CaptureOutput is in the broker scope, NOT in subject policy -> must
        // remain denied even after live scope re-resolution.
        write_msg(&mut client, &Request::CaptureOutput { region: None }).unwrap();
        match recv_response(&rx) {
            Response::Error { message } => assert!(message.contains("out of scope"), "{message}"),
            other => panic!("delegated CaptureOutput must be denied, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn anonymous_connection_is_denied_read_observations_by_default() {
    let handler = StreamHandler::new();
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                41,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: ConnectionCapabilities::QUERY,
                scope: None,
                lease: None,
                agent: None,
                delegated_subject: None,
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        for req in [
            Request::GetWindows,
            Request::GetOutputs,
            Request::GetWorkspaces,
            Request::GetSettings,
            Request::GetSystemStatus,
        ] {
            write_msg(&mut client, &req).unwrap();
            assert!(
                matches!(recv_response(&rx), Response::Error { .. }),
                "anonymous read {req:?} must fail closed"
            );
        }
        drop(client);
    });
}

#[test]
fn inject_output_input_enforces_output_id_scope_allowlist() {
    struct OutputScopedInputHandler;
    impl Handler for OutputScopedInputHandler {
        fn policy_caps(&self) -> ConnectionCapabilities {
            ConnectionCapabilities {
                query: true,
                control: true,
                input: true,
                session: false,
                interaction_domain: false,
            }
        }
        fn windows(&self) -> Vec<tessera_desktop::window::Window> {
            Vec::new()
        }
        fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
            tessera_desktop::workspace::WorkspaceSnapshot {
                outputs: vec![
                    tessera_desktop::workspace::OutputSnapshot {
                        id: tessera_desktop::workspace::OutputId(1),
                        connector: "HDMI-A-1".into(),
                        current: None,
                        workspaces: Vec::new(),
                    },
                    tessera_desktop::workspace::OutputSnapshot {
                        id: tessera_desktop::workspace::OutputId(2),
                        connector: "DP-1".into(),
                        current: None,
                        workspaces: Vec::new(),
                    },
                ],
            }
        }
        fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
            Vec::new()
        }
        fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
            tessera_protocol::journal::JournalSnapshot {
                entries: Vec::new(),
                oldest_seq: 0,
                latest_seq: 0,
            }
        }
        fn resolve_scope(&self, name: &str) -> Option<Scope> {
            (name == "hdmi-input").then(|| Scope {
                outputs: Some(vec![tessera_desktop::workspace::OutputId(1)]),
                ops: Some(vec![ActorCapability::InjectInput]),
                ..Scope::default()
            })
        }
        fn command(
            &self,
            _conn_id: u64,
            _subject: Option<&str>,
            _cmd: Command,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    let handler = OutputScopedInputHandler;
    std::thread::scope(|scope| {
        let (server_end, mut client) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(OUTBOUND_QUEUE_DEPTH);
        let handler = &handler;
        scope.spawn(move || {
            let subs = Mutex::new(HashMap::new());
            let journal_subs = Mutex::new(HashMap::new());
            let streams = Mutex::new(HashMap::new());
            let next_sub = AtomicU64::new(0);
            let next_lease = AtomicU64::new(1);
            let mut read = server_end.try_clone().unwrap();
            let shutdown = Arc::new(server_end);
            let wake = RequestWake::default();
            drive_read_loop(
                &mut read,
                &tx,
                handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                42,
                std::process::id(),
            )
        });
        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: handler.policy_caps(),
                scope: Some("hdmi-input".to_owned()),
                lease: Some(tessera_protocol::LeaseRequest::default()),
                agent: None,
                delegated_subject: None,
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        // Allowed output connector (OutputId(1) == "HDMI-A-1") -> Ok.
        write_msg(
            &mut client,
            &Request::Do {
                cmd: Command::InjectOutputInput {
                    connector: "HDMI-A-1".into(),
                    actions: vec![tessera_primitives::input::SyntheticInputAction::KeyPress {
                        code: 30,
                    }],
                },
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Ok));

        // Disallowed output connector (OutputId(2) == "DP-1") -> Denied.
        write_msg(
            &mut client,
            &Request::Do {
                cmd: Command::InjectOutputInput {
                    connector: "DP-1".into(),
                    actions: vec![tessera_primitives::input::SyntheticInputAction::KeyPress {
                        code: 30,
                    }],
                },
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::Error { message } => assert!(message.contains("out of scope"), "{message}"),
            other => panic!("out-of-scope output input must be denied, got {other:?}"),
        }
        drop(client);
    });
}

#[test]
fn wait_delivery_rechecks_window_and_pixel_access_after_queueing() {
    use tessera_protocol::{ActorChangeFact, ActorWaitOutcome, ActorWaitPredicate};
    let window = tessera_primitives::WindowId(7);
    let region = tessera_primitives::Rect::new(2, 3, 5, 6);
    let scope = Scope {
        ops: Some(vec![
            ActorCapability::ObserveInteractionDomain,
            ActorCapability::CaptureInteractionDomain,
        ]),
        windows: Some(vec![window]),
        ..Scope::default()
    };
    let delivery = || writer::ActorWaitDelivery {
        binding: LiveScopeBinding {
            connection_id: 9,
            session: tessera_authority::authority::ActorSessionId(1),
            name: Some("cu-test".into()),
            principal: None,
            delegated_subject: None,
            fallback: Scope::default(),
        },
        domain: tessera_authority::interaction_domain::InteractionDomainId(2),
        authorized: scope.clone(),
        predicate: ActorWaitPredicate::WindowRegionUpdated { window, region },
        outcome: ActorWaitOutcome::Matched {
            fact: ActorChangeFact::WindowRegionUpdated { window, region },
            view_cursor: "cursor".into(),
        },
    };
    let mut handler = ComputerUseTestHandler {
        act_calls: AtomicU64::new(0),
        scope: scope.clone(),
    };
    assert!(matches!(
        delivery().response(&handler),
        Response::InteractionDomainChangeWaited {
            outcome: ActorWaitOutcome::Matched { .. }
        }
    ));
    for narrowed in [
        Scope {
            windows: Some(Vec::new()),
            ..scope.clone()
        },
        Scope {
            ops: Some(vec![ActorCapability::ObserveInteractionDomain]),
            ..scope.clone()
        },
        Scope {
            ops: Some(vec![ActorCapability::CaptureInteractionDomain]),
            ..scope.clone()
        },
        Scope {
            interaction_domains: Some(Vec::new()),
            ..scope.clone()
        },
    ] {
        let pending = delivery();
        handler.scope = narrowed;
        assert!(matches!(
            pending.response(&handler),
            Response::InteractionDomainChangeWaited {
                outcome: ActorWaitOutcome::Cancelled { .. }
            }
        ));
    }
}

#[test]
fn output_delivery_refuses_a_previous_desktop_activation_or_changed_ceiling() {
    let mut handler = ComputerUseTestHandler {
        act_calls: AtomicU64::new(0),
        scope: Scope {
            ask_ops: Some(vec![ActorCapability::ControlDesktop]),
            ops: Some(vec![]),
            ..Scope::default()
        },
    };
    let mut binding = LiveScopeBinding {
        connection_id: 9,
        session: tessera_authority::authority::ActorSessionId(1),
        name: Some("cu-test".into()),
        principal: Some(tessera_authority::authority::ActorPrincipal::new("prin_desktop").unwrap()),
        delegated_subject: None,
        fallback: Scope::default(),
    };
    let report = || tessera_protocol::DesktopReport {
        state: tessera_protocol::DesktopState::Active,
        remaining_ms: 1000,
        actions_dispatched: 0,
        observation: Some(tessera_protocol::DesktopObservation {
            observation_token: tessera_protocol::ObservationToken::generate().unwrap(),
            ttl_ms: 1000,
            windows: vec![],
            outputs: vec![],
            workspaces: handler.workspaces(),
        }),
    };
    let now = std::time::Instant::now();
    let later = now + std::time::Duration::from_secs(5);
    for (epoch, deadline) in [(1, later), (2, now)] {
        assert!(matches!(
            binding.desktop_observation_response(&handler, report(), epoch, deadline),
            Response::Error { .. }
        ));
    }
    assert!(matches!(
        binding.desktop_observation_response(&handler, report(), 2, later),
        Response::DesktopControl { .. }
    ));
    assert!(binding.output_authorized(&handler, Some(2)));
    assert!(!binding.output_authorized(&handler, Some(1)));
    assert!(!binding.output_authorized(&handler, None));
    binding.connection_id = 10;
    assert!(!binding.output_authorized(&handler, Some(2)));
    binding.connection_id = 9;
    handler.scope.outputs = Some(Vec::new());
    assert!(!binding.output_authorized(&handler, Some(2)));
    handler.scope.outputs = None;
    handler.scope.ask_ops = None;
    assert!(!binding.output_authorized(&handler, Some(2)));
}

#[test]
fn test_inv_entry_enforces_authority_fail_closed() {
    let (mut client, mut server_end) = UnixStream::pair().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(16);
    let subs = Mutex::new(HashMap::new());
    let journal_subs = Mutex::new(HashMap::new());
    let streams = Mutex::new(HashMap::new());
    let next_sub = AtomicU64::new(1);
    let next_lease = AtomicU64::new(1);
    let shutdown = Arc::new(UnixStream::pair().unwrap().0);
    let wake = RequestWake::default();

    // Query-only connection: must discover only query entries, fail closed on
    // mutating InvokeEntry, and return DesktopContext only for permitted classes.
    let handler = ComputerUseTestHandler {
        act_calls: AtomicU64::new(0),
        scope: Scope {
            ops: Some(vec![ActorCapability::ObserveWorkspaces]),
            ..Scope::default()
        },
    };

    std::thread::scope(|s| {
        s.spawn(|| {
            drive_read_loop(
                &mut server_end,
                &tx,
                &handler,
                &subs,
                &journal_subs,
                &streams,
                &next_sub,
                &next_lease,
                &shutdown,
                &wake,
                99,
                std::process::id(),
            )
        });

        write_msg(
            &mut client,
            &Request::Hello {
                version: PROTOCOL_VERSION,
                caps: ConnectionCapabilities {
                    query: true,
                    control: false,
                    input: false,
                    session: false,
                    interaction_domain: false,
                },
                scope: Some("cu-test".into()),
                lease: None,
                agent: None,
                delegated_subject: None,
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Hello { .. }));

        // ListEntries must only expose entries permitted by BOTH connection
        // capabilities AND the live ActorScope (fail-closed, ADR-0340).
        write_msg(&mut client, &Request::ListEntries).unwrap();
        match recv_response(&rx) {
            Response::Entries { entries } => {
                let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
                assert_eq!(
                    ids,
                    vec!["desktop.context", "workspace.list"],
                    "ObserveWorkspaces-only scope must only discover desktop.context and workspace.list"
                );
            }
            other => panic!("expected Entries, got {other:?}"),
        }

        // GetDesktopContext must populate only workspaces (the one granted observation)
        // and omit outputs, windows, settings, system, notifications, interaction_domains.
        write_msg(&mut client, &Request::GetDesktopContext).unwrap();
        match recv_response(&rx) {
            Response::DesktopContext { context } => {
                assert!(context.workspaces.is_some());
                assert!(context.outputs.is_none());
                assert!(context.windows.is_none());
                assert!(context.settings.is_none());
                assert!(context.system.is_none());
                assert!(context.notifications.is_none());
                assert!(context.interaction_domains.is_none());
            }
            other => panic!("expected DesktopContext, got {other:?}"),
        }

        // InvokeEntry on a mutating action must fail closed without control cap.
        write_msg(
            &mut client,
            &Request::InvokeEntry {
                id: "audio.toggle_mute".into(),
                params: serde_json::json!({}),
                expected_settings_revision: None,
            },
        )
        .unwrap();
        assert!(matches!(recv_response(&rx), Response::Error { .. }));

        // InvokeEntry on an authorized query succeeds with ReadOnly risk.
        write_msg(
            &mut client,
            &Request::InvokeEntry {
                id: "workspace.list".into(),
                params: serde_json::json!({}),
                expected_settings_revision: None,
            },
        )
        .unwrap();
        match recv_response(&rx) {
            Response::EntryResult { id, risk, .. } => {
                assert_eq!(id, "workspace.list");
                assert_eq!(risk, tessera_protocol::EntryRisk::ReadOnly);
            }
            other => panic!("expected EntryResult, got {other:?}"),
        }

        drop(client);
    });
}
