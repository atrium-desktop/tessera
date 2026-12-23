//! The compositor side of the IPC.
//!
//! [`Server::start`] binds a unix socket and spawns an accept thread; each
//! connection runs two helper threads — a reader that drives the protocol and
//! a writer that is the sole owner of the write half (so responses and
//! pushed events never contend). Mutations arrive as [`Command`]s through
//! [`Handler::command`], which the compositor forwards to its main loop:
//! the Wayland server state is not `Send`, so a connection thread must not
//! touch it directly. See ADR-0027.
//!
//! The mutation journal (ADR-0033) has a separate subscriber set
//! ([`Server::broadcast_journal`]) so status bars receiving the coarse event
//! stream are not flooded with per-command entries.

use std::collections::HashMap;
use std::io;
use std::net::Shutdown;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::codec::{read_msg, write_msg};
pub use tessera_authority::authority::{AgentIdentity, PairedAgent};
use tessera_protocol::journal::{JournalEntry, JournalMutation};
use tessera_protocol::schema::{
    ActorActionIntent, ActorActionReceipt, ActorCapability, AgentGrantInfo, AgentIssued,
    AgentPrincipalInfo, AuthorizationDecision, Command, CommandScopePolicy, ConnectionCapabilities,
    Event, InteractionDomainAction, InteractionDomainActionResult, InteractionDomainCapture,
    InteractionDomainObservation, LOCAL_AGENT_ADMIN_SCOPE, LOCAL_IDLE_SCOPE,
    LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE, LOCAL_NORA_SCOPE, LOCAL_OWNER_ADMIN_SCOPE,
    LOCAL_PORTAL_SCOPE, LOCAL_SETTINGS_SCOPE, LOCAL_SHELL_SCOPE, LeaseGrant, MAX_TRANSACT_OPS,
    PROTOCOL_VERSION, Request, Response, Scope, SettingsAction, SettingsReceipt, SettingsSnapshot,
    TransactOp,
};

/// Large output-capture payload transferred as a sealed memfd by the IPC
/// writer. It intentionally is not part of the JSON schema.
#[derive(Debug, Clone)]
pub struct CaptureOutputPayload {
    pub width: u32,
    pub height: u32,
    pub png: Vec<u8>,
}

/// Correlated Interaction Domain metadata and its PNG. The writer serializes only
/// `capture` and passes `png` as a sealed memfd.
#[derive(Debug, Clone)]
pub struct CaptureInteractionDomainPayload {
    pub capture: InteractionDomainCapture,
    pub png: Vec<u8>,
}

/// Correlated window-capture metadata and its PNG. The writer serializes
/// only `capture` and passes `png` as a sealed memfd.
#[derive(Debug, Clone)]
pub struct CaptureWindowPayload {
    pub capture: tessera_protocol::schema::WindowCapture,
    pub png: Vec<u8>,
}

use tessera_primitives::stream::{StreamFramePayload, StreamInfo, StreamSlotTable};
#[cfg(test)]
use tessera_primitives::stream::{StreamPixelFrame, StreamSlotFrame};
#[cfg(test)]
use tessera_protocol::schema::StreamPixelFormat;

/// Frames a single stream may have queued to its connection writer before
/// the producer starts dropping (ADR-0052: bounded lanes, drop never block).
const STREAM_LANE_DEPTH: u32 = 2;

/// Responses, pushed events, and detached payloads share one bounded writer
/// inbox per connection. Request threads may backpressure on it; compositor
/// producers always use `try_send` and never wait for a slow peer.
const OUTBOUND_QUEUE_DEPTH: usize = 64;
const MAX_CONNECTIONS: u32 = 256;
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

struct ConnectionPermit {
    active: Arc<AtomicU32>,
}

impl ConnectionPermit {
    fn acquire(active: &Arc<AtomicU32>) -> Option<Self> {
        active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_CONNECTIONS).then_some(count + 1)
            })
            .ok()
            .map(|_| Self {
                active: Arc::clone(active),
            })
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Re-resolvable authority for work that can outlive the request that
/// started it. Named scopes and authenticated principal ceilings are read
/// again at the final effect boundary; anonymous compatibility clients use
/// only their handshake-time ceiling.
#[derive(Debug, Clone)]
struct LiveScopeBinding {
    connection_id: u64,
    session: tessera_authority::authority::ActorSessionId,
    name: Option<String>,
    principal: Option<tessera_authority::authority::ActorPrincipal>,
    delegated_subject: Option<tessera_protocol::AppIdentity>,
    fallback: Scope,
}

impl LiveScopeBinding {
    fn desktop_permitted(&self, scope: &Scope) -> bool {
        self.principal.is_some()
            && self.delegated_subject.is_none()
            && scope.can_request_desktop_control()
    }

    fn output_authorized<H: Handler>(&self, handler: &H, generation: Option<u64>) -> bool {
        let Some(scope) = self.resolve(handler) else {
            return false;
        };
        match generation {
            Some(epoch) => {
                self.desktop_permitted(&scope)
                    && handler.authorize_actor_session(self.session).is_ok()
                    && self.principal.as_deref().is_some_and(|principal| {
                        handler.desktop_generation(self.connection_id, principal) == Some(epoch)
                    })
            }
            None => scope.pregrants(ActorCapability::CaptureOutput),
        }
    }

    fn resolve<H: Handler>(&self, handler: &H) -> Option<Scope> {
        effective_scope(
            handler,
            self.name.as_deref(),
            &self.fallback,
            self.principal.as_ref().map(AsRef::as_ref),
            self.delegated_subject.as_ref(),
        )
    }
}

/// One live stream's delivery lane into its connection's writer thread.
struct StreamLane {
    conn_id: u64,
    tx: SyncSender<Outbound>,
    scope: LiveScopeBinding,
    target: tessera_protocol::schema::StreamTarget,
    /// The protocol version the owning connection negotiated. Events added
    /// after a stream started (e.g. `StreamGeometryChanged`, version 29) are
    /// only pushed to lanes new enough to decode them; an older client just
    /// observes frames stop.
    version: u32,
    lease_deadline: Arc<Mutex<std::time::Instant>>,
    /// Frames handed to the writer but not yet written. The producer
    /// (`Server::push_stream_frame`) increments and the writer decrements, so
    /// a slow consumer's backlog is bounded at [`STREAM_LANE_DEPTH`].
    queued: Arc<AtomicU32>,
}

/// One event subscription plus a connection shutdown handle. If its bounded
/// writer queue fills, the broadcaster closes the socket: silently dropping
/// a journal or invalidation event would leave the client with an
/// unknowingly stale projection. Every live subscription carries a `filter`
/// binding (ADR-0125, ADR-0304): delivery is gated per event by the lane's
/// live scope, re-resolved at broadcast time so scope or ceiling changes take
/// effect mid-stream.
#[derive(Clone)]
struct SubscriptionLane {
    tx: SyncSender<Outbound>,
    shutdown: Option<Arc<UnixStream>>,
    filter: Option<LiveScopeBinding>,
    /// Optional topic allowlist for journal subscriptions (ADR-0260).
    /// `None` delivers every topic permitted by `filter`.
    topics: Option<Vec<tessera_protocol::EventTopic>>,
    /// The protocol version the connection negotiated; events newer than it
    /// are withheld rather than sent undecodable.
    version: u32,
}

impl SubscriptionLane {
    fn try_send(&self, outbound: Outbound) -> bool {
        if self.tx.try_send(outbound).is_ok() {
            return true;
        }
        if let Some(stream) = &self.shutdown {
            let _ = stream.shutdown(Shutdown::Both);
        }
        false
    }
}

/// Delivery-time lane predicates installed with the concrete handler when
/// the server starts. Every live subscription binds its scope and is filtered
/// per event (ADR-0125, ADR-0304).
type EventFilter = Arc<dyn Fn(&Event, &LiveScopeBinding) -> bool + Send + Sync>;
type JournalFilter = Arc<dyn Fn(&JournalEntry, &LiveScopeBinding) -> bool + Send + Sync>;

/// Observation capabilities that authorize receiving at least one coarse event
/// on a [`Request::Subscribe`] lane. Kept in lockstep with
/// [`event_observe_capability`].
const COARSE_EVENT_OBSERVE_CAPABILITIES: [ActorCapability; 6] = [
    ActorCapability::ObserveWindows,
    ActorCapability::ObserveWorkspaces,
    ActorCapability::ObserveNotifications,
    ActorCapability::ObserveInteractionDomains,
    ActorCapability::ObserveSettings,
    ActorCapability::ObserveSystem,
];

/// Whether `scope` pregrants at least one observation capability deliverable
/// on a coarse [`Request::Subscribe`] lane (ADR-0304).
fn scope_permits_any_coarse_event(scope: &Scope) -> bool {
    COARSE_EVENT_OBSERVE_CAPABILITIES
        .iter()
        .any(|&cap| scope.permits_observation(cap))
}

/// The coarse event's matching observation capability, or `None` for events
/// that never travel on a coarse lane (journal entries and stream frames).
fn event_observe_capability(ev: &Event) -> Option<ActorCapability> {
    Some(match ev {
        Event::WindowsChanged | Event::SpaceUseChanged { .. } => ActorCapability::ObserveWindows,
        Event::WorkspaceChanged => ActorCapability::ObserveWorkspaces,
        Event::Notified { .. } | Event::NotificationsChanged { .. } => {
            ActorCapability::ObserveNotifications
        }
        Event::InteractionDomainsChanged { .. } | Event::InteractionDomainDamaged { .. } => {
            ActorCapability::ObserveInteractionDomains
        }
        Event::SettingsChanged { .. } => ActorCapability::ObserveSettings,
        Event::SystemStatusChanged => ActorCapability::ObserveSystem,
        Event::Journal { .. }
        | Event::StreamFrame { .. }
        | Event::StreamEnded { .. }
        | Event::StreamGeometryChanged { .. } => {
            return None;
        }
    })
}

/// Install the handler-bound lane predicates on the broadcaster pair. Agent
/// lanes re-resolve their scope at every broadcast, so a revoked named
/// scope or a forgotten principal silently stops delivery.
fn install_lane_filters<H: Handler + 'static>(
    handler: &Arc<H>,
    event_filter: &Mutex<Option<EventFilter>>,
    journal_filter: &Mutex<Option<JournalFilter>>,
) {
    let events = Arc::clone(handler);
    *event_filter.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move |ev, binding| {
        let Some(op) = event_observe_capability(ev) else {
            return true;
        };
        let Some(scope) = binding.resolve(&*events) else {
            return false;
        };
        scope.permits_observation(op)
    }));
    let journal = Arc::clone(handler);
    *journal_filter.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Arc::new(move |entry, binding| {
            let Some(scope) = binding.resolve(&*journal) else {
                return false;
            };
            journal_entry_permitted(entry, &scope, binding.principal.as_ref().map(AsRef::as_ref))
        }));
}

/// Subscriber ids are globally unique across connections and subscription
/// types (coarse events vs. journal entries).
type SubId = u64;

/// What the writer thread sends on the wire. Both kinds go through one inbox
/// so the writer is the single owner of the write half.
#[derive(Debug)]
enum Outbound {
    Response(Response),
    Observation {
        observation: InteractionDomainObservation,
        scope: LiveScopeBinding,
        authorized: Scope,
    },
    DesktopObservation {
        report: tessera_protocol::DesktopReport,
        scope: LiveScopeBinding,
        generation: u64,
        deadline: std::time::Instant,
    },
    ActorWait(writer::ActorWaitDelivery),
    Event(Event),
    /// Zero-copy fan-out for unified observability bus entries (ADR-0260):
    /// the broadcaster clones only the `Arc`, and each connection's writer
    /// thread serializes directly from the shared reference.
    JournalEvent(Arc<JournalEntry>),
    /// A `StreamOutputStarted` reply for a zero-copy dmabuf stream
    /// (protocol 25): the JSON response first, then the slot table's
    /// descriptors, one `0xfd`-marked `SCM_RIGHTS` message per slot in slot
    /// order. Sharing the ordered writer channel keeps the reply and its
    /// descriptors atomic with respect to other messages.
    StreamStarted {
        response: Response,
        table: StreamSlotTable,
    },
    CaptureOutput {
        desktop_generation: Option<u64>,
        payload: CaptureOutputPayload,
        lease_deadline: std::time::Instant,
        scope: LiveScopeBinding,
    },
    CaptureInteractionDomain {
        payload: CaptureInteractionDomainPayload,
        lease_deadline: std::time::Instant,
        scope: LiveScopeBinding,
        authorized: Scope,
    },
    CaptureWindow {
        desktop_generation: Option<u64>,
        payload: CaptureWindowPayload,
        lease_deadline: std::time::Instant,
        scope: LiveScopeBinding,
        /// The request was authorized through a runtime grant rather than
        /// the scope's pregranted operations (ADR-0088).
        via_grant: bool,
    },
    StreamFrame {
        payload: StreamFramePayload,
        lease_deadline: Arc<Mutex<std::time::Instant>>,
        scope: LiveScopeBinding,
        target: tessera_protocol::schema::StreamTarget,
        queued: Arc<AtomicU32>,
    },
}

mod handler;
pub use handler::{ActInInteractionDomainOutcome, Handler};
#[derive(Clone, Default)]
pub struct JournalBroadcaster {
    subscribers: Arc<Mutex<HashMap<SubId, SubscriptionLane>>>,
    filter: Arc<Mutex<Option<JournalFilter>>>,
}

impl JournalBroadcaster {
    /// Zero-copy fan-out of one observability bus entry to every journal
    /// subscriber whose topic filter and live scope permit it (ADR-0260).
    pub fn broadcast(&self, entry: Arc<JournalEntry>) {
        let filter = self
            .filter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, sender| {
                if !journal_decodable(&entry, sender.version) {
                    return true;
                }
                if let Some(topics) = &sender.topics
                    && !topics.contains(&entry.topic)
                {
                    return true;
                }
                if let (Some(filter), Some(binding)) = (&filter, &sender.filter)
                    && !filter(&entry, binding)
                {
                    return true;
                }
                sender.try_send(Outbound::JournalEvent(Arc::clone(&entry)))
            });
    }
}

/// A bound IPC server. The accept thread runs until the handle is dropped
/// (process exit) or the listener errors. `Drop` unlinks the socket file
/// through the identity-verified [`SocketGuard`](crate::socket_paths::SocketGuard)
/// so a restart rebinds cleanly while a successor's socket is never
/// deleted (ADR-0147 Decision 4).
pub struct Server {
    _accept: thread::JoinHandle<()>,
    /// Owns the socket file's lifecycle: dropped after the accept thread
    /// shuts down, unlinks exactly the file this server bound (ADR-0147
    /// Decision 4). Never read; held for its Drop.
    _socket: crate::socket_paths::SocketGuard,
    subs: Arc<Mutex<HashMap<SubId, SubscriptionLane>>>,
    journal_broadcaster: JournalBroadcaster,
    event_filter: Arc<Mutex<Option<EventFilter>>>,
    streams: Arc<Mutex<HashMap<u64, StreamLane>>>,
    /// Optional compositor event-loop wakeup. Every inbound IPC request
    /// signals it before dispatch: the compositor may be asleep with no
    /// Wayland traffic, and a command that mutates window, workspace, or
    /// chrome state must not wait for the one-second maintenance tick.
    wake: Arc<RequestWake>,
}

/// One eventfd/pipe write handle shared by every connection thread.
///
/// The fd is owned by an `Arc` so a connection thread can never observe a
/// closed descriptor while it signals. `None` keeps the server usable in unit
/// tests that run without a compositor event loop.
#[derive(Default)]
pub(crate) struct RequestWake {
    fd: Mutex<Option<Arc<std::os::fd::OwnedFd>>>,
}

impl RequestWake {
    pub(crate) fn set(&self, fd: Option<Arc<std::os::fd::OwnedFd>>) {
        *self.fd.lock().unwrap_or_else(|e| e.into_inner()) = fd;
    }

    pub(crate) fn signal(&self) {
        let fd = self.fd.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(fd) = fd else { return };
        let value = 1u64;
        let written = unsafe {
            libc::write(
                std::os::fd::AsRawFd::as_raw_fd(fd.as_ref()),
                (&value as *const u64).cast(),
                std::mem::size_of::<u64>(),
            )
        };
        // A full eventfd means the compositor is already awake; either way the
        // request is queued on its channel and will be drained. A closed fd
        // means the loop is shutting down. Neither is actionable here.
        let _ = written;
    }
}

impl Server {
    /// Bind `path`, remove a stale socket first, and start serving. The
    /// bind happens synchronously before the accept thread spawns, so a
    /// caller connecting immediately after `start` returns does not race.
    pub fn start<H: Handler + 'static>(path: &Path, handler: Arc<H>) -> io::Result<Server> {
        Self::start_with_journal_broadcaster(path, handler, JournalBroadcaster::default())
    }

    /// Start with a pre-created broadcaster. Production uses this form so
    /// every journal producer can serialize durable append plus broadcast
    /// under the same journal lock before the socket accepts a client.
    pub fn start_with_journal_broadcaster<H: Handler + 'static>(
        path: &Path,
        handler: Arc<H>,
        journal_broadcaster: JournalBroadcaster,
    ) -> io::Result<Server> {
        Self::start_with_journal_broadcaster_and_thread_init(
            path,
            handler,
            journal_broadcaster,
            None,
        )
    }

    /// Like [`Self::start_with_journal_broadcaster`], running `on_accept_start`
    /// at the top of the `tessera-ipc-accept` thread before accepting
    /// connections. Callers whose main thread runs under realtime scheduling
    /// or a dedicated CPU pin pass a hook that demotes the accept thread (and
    /// therefore every connection and writer thread it spawns) off the frame
    /// core (ADR-0305).
    pub fn start_with_journal_broadcaster_and_thread_init<H: Handler + 'static>(
        path: &Path,
        handler: Arc<H>,
        journal_broadcaster: JournalBroadcaster,
        on_accept_start: Option<fn()>,
    ) -> io::Result<Server> {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_socket() => match UnixStream::connect(path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("IPC socket {} is already serving", path.display()),
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(path)?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            },
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("refusing to replace non-socket path {}", path.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // The guard takes ownership BEFORE the bind: it reclaims a stale
        // socket file so UnixListener::bind finds a free path, and its
        // identity is observed after the bind so Drop unlinks exactly
        // what this server bound (ADR-0147 Decision 4).
        let mut socket = crate::socket_paths::SocketGuard::bind(path.to_path_buf())?;
        let listener = match UnixListener::bind(path) {
            Ok(listener) => listener,
            Err(error) => {
                drop(socket);
                return Err(error);
            }
        };
        if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            drop(socket);
            return Err(error);
        }
        if let Err(error) = socket.observe_bound() {
            drop(socket);
            return Err(error);
        }
        let subs = Arc::new(Mutex::new(HashMap::new()));
        let journal_subs = Arc::clone(&journal_broadcaster.subscribers);
        let streams = Arc::new(Mutex::new(HashMap::new()));
        let event_filter: Arc<Mutex<Option<EventFilter>>> = Arc::new(Mutex::new(None));
        install_lane_filters(&handler, &event_filter, &journal_broadcaster.filter);
        let next_sub = Arc::new(AtomicU64::new(0));
        let next_lease = Arc::new(AtomicU64::new(1));
        let next_conn = Arc::new(AtomicU64::new(1));
        let active_connections = Arc::new(AtomicU32::new(0));
        let wake = Arc::new(RequestWake::default());
        let wake_for_accept = Arc::clone(&wake);
        let subs_for_accept = Arc::clone(&subs);
        let journal_subs_for_accept = Arc::clone(&journal_subs);
        let streams_for_accept = Arc::clone(&streams);
        let next_for_accept = Arc::clone(&next_sub);
        let lease_for_accept = Arc::clone(&next_lease);
        let conn_for_accept = Arc::clone(&next_conn);
        let active_for_accept = Arc::clone(&active_connections);
        let accept = match thread::Builder::new()
            .name("tessera-ipc-accept".into())
            .spawn(move || {
                // If started from a realtime compositor main thread, explicitly
                // demote the IPC accept thread (and therefore every connection
                // and writer thread it spawns) back to ordinary SCHED_OTHER.
                demote_thread_to_normal_scheduling();
                if let Some(init) = on_accept_start {
                    init();
                }
                accept_loop(
                    listener,
                    handler,
                    subs_for_accept,
                    journal_subs_for_accept,
                    streams_for_accept,
                    next_for_accept,
                    lease_for_accept,
                    conn_for_accept,
                    active_for_accept,
                    wake_for_accept,
                )
            }) {
            Ok(accept) => accept,
            Err(error) => {
                let _ = std::fs::remove_file(path);
                return Err(error);
            }
        };
        Ok(Server {
            _accept: accept,
            _socket: socket,
            subs,
            journal_broadcaster,
            event_filter,
            streams,
            wake,
        })
    }

    /// Install the compositor's event-loop wakeup. Every inbound request
    /// signals this descriptor before it is dispatched, so a command applied
    /// while the compositor is idle is observed on the next loop iteration
    /// instead of the next maintenance timeout.
    pub fn set_wakeup_fd(&self, fd: Arc<std::os::fd::OwnedFd>) {
        self.wake.set(Some(fd));
    }
    /// Push a coarse event to every subscribed connection (ADR-0027).
    ///
    /// Delivery is bounded and fail-closed: a full or disconnected lane is
    /// removed and its socket is shut down, forcing the client to reconnect
    /// and obtain a fresh authoritative snapshot instead of continuing after
    /// a silently missed invalidation. Every subscribed lane receives the
    /// event only when its live scope permits observing it (ADR-0125, ADR-0304).
    pub fn broadcast(&self, ev: Event) {
        let filter = self
            .event_filter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, lane| {
                if lane.version < ev.min_version() {
                    return true;
                }
                if let (Some(filter), Some(binding)) = (&filter, &lane.filter)
                    && !filter(&ev, binding)
                {
                    return true;
                }
                lane.try_send(Outbound::Event(ev.clone()))
            });
    }

    /// Push a journal entry to every journal-subscribed connection
    /// (ADR-0033). Separate from [`broadcast`](Self::broadcast) so coarse
    /// subscribers are not flooded with per-command entries.
    pub fn broadcast_journal(&self, entry: Arc<JournalEntry>) {
        self.journal_broadcaster.broadcast(entry);
    }

    /// Queue one presented frame for delivery to a stream (ADR-0052). Called
    /// from the compositor main loop after a readback completes. Bounded:
    /// returns `false` without queueing when the stream is unknown or already
    /// has two frames in flight, so a slow consumer can
    /// never stall the producer or grow the queue; the caller counts the drop.
    pub fn push_stream_frame(&self, payload: StreamFramePayload) -> bool {
        let (tx, scope, target, lease_deadline, queued) = {
            let streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lane) = streams.get(&payload.stream_id()) else {
                return false;
            };
            if lane.queued.load(Ordering::Acquire) >= STREAM_LANE_DEPTH {
                return false;
            }
            (
                lane.tx.clone(),
                lane.scope.clone(),
                lane.target.clone(),
                Arc::clone(&lane.lease_deadline),
                Arc::clone(&lane.queued),
            )
        };
        queued.fetch_add(1, Ordering::AcqRel);
        if tx
            .try_send(Outbound::StreamFrame {
                payload,
                lease_deadline,
                scope,
                target,
                queued: Arc::clone(&queued),
            })
            .is_err()
        {
            queued.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// End a stream from the server side (output geometry change, compositor
    /// shutdown): unregister its lane and notify the client. The caller drops
    /// its own stream state separately.
    pub fn end_stream(&self, stream_id: u64, reason: &str) {
        let lane = self
            .streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&stream_id);
        if let Some(lane) = lane {
            let _ = lane.tx.try_send(Outbound::Event(Event::StreamEnded {
                stream_id,
                reason: reason.to_owned(),
            }));
        }
    }

    /// Notify a stream that its target geometry changed (protocol 29,
    /// ADR-0126): the lane stays registered — the stream object survives,
    /// frozen, until the client restarts it — and the compositor produces
    /// no further frames for it. The event only goes to lanes that
    /// negotiated version 29 or later; an older client cannot decode it and
    /// simply observes frames stop, which is the documented degradation.
    /// Returns `false` when the stream is unknown.
    pub fn stream_geometry_changed(&self, stream_id: u64, width: u32, height: u32) -> bool {
        let tx = {
            let streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lane) = streams.get(&stream_id) else {
                return false;
            };
            if lane.version < 29 {
                return true;
            }
            lane.tx.clone()
        };
        let _ = tx.try_send(Outbound::Event(Event::StreamGeometryChanged {
            stream_id,
            width,
            height,
        }));
        true
    }
}

/// Demote the calling thread to `SCHED_OTHER` at `nice 0`.
///
/// Called at the start of `tessera-ipc-accept` so that when the compositor's
/// main thread has already entered realtime scheduling before starting IPC
/// (ADR-0305), neither the accept thread nor any per-connection reader/writer
/// thread it spawns inherits realtime priority.
fn demote_thread_to_normal_scheduling() {
    #[cfg(target_os = "linux")]
    {
        let param = libc::sched_param { sched_priority: 0 };
        // SAFETY: `sched_setscheduler` and `setpriority` on tid 0 only modify
        // the calling thread's scheduling policy and nice value.
        unsafe {
            let _ = libc::sched_setscheduler(0, libc::SCHED_OTHER, &param);
            let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 0);
        }
    }
}

mod connection;
use connection::accept_loop;
mod authorization;
use authorization::*;
mod dispatch;
use dispatch::drive_read_loop;
mod writer;
use writer::{
    write_interaction_domain_capture, write_output_capture, write_stream_frame,
    write_stream_started, write_window_capture,
};
#[cfg(test)]
mod tests;
