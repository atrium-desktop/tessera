//! The compositor IPC link: the snapshots the shell presents and the actions
//! its components emit (ADR-0297).
//!
//! Two threads keep blocking socket I/O off the render thread:
//!
//! - the **command** connection claims the built-in `tessera-shell` scope
//!   (`query`, `control`, `session`), fetches snapshots, executes actions in
//!   order and renews its lease while idle. If the compositor refuses the
//!   scope to this executable, the connection is query-only and every action
//!   is refused with that reason;
//! - the **watch** connection subscribes to compositor events. A posted
//!   notification is forwarded as is; every other change asks the command
//!   thread for a fresh snapshot.
//!
//! Both reconnect with a bounded backoff.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use tessera_desktop::notify::Notification;
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot};
use tessera_desktop::system::SystemStatus;
use tessera_desktop::window::{SpaceUse, Window};
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_ipc::{Client, is_transport_failure};
use tessera_protocol::{Command, ConnectionCapabilities, EntryCall, Event};
use tessera_wl_client::WakeSender;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const LEASE_TTL_MS: u64 = 60_000;
const BACKOFF_START: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// How long the command thread waits for work when no lease needs renewing.
const IDLE_WAKE: Duration = Duration::from_secs(30);

/// What the link reports to the shell.
#[derive(Debug)]
pub enum LinkEvent {
    #[cfg(feature = "chrome-dial")]
    DialChanged,
    Settings(Box<SettingsSnapshot>),
    SystemStatus(Box<SystemStatus>),
    Notified(Box<Notification>),
    Notifications(Vec<Notification>),
    Workspaces(Box<WorkspaceSnapshot>),
    Windows {
        visible: Vec<Window>,
        all: Vec<Window>,
    },
    DesktopEntries(Vec<tessera_launch_services::DesktopEntrySpec>),
    SpaceUse(SpaceUse),
    /// The compositor refused an action; the snapshot that follows restores
    /// the authoritative state.
    Refused(String),
}

/// One unified semantic desktop intent executed on the command connection in
/// order (ADR-0340). Replaces the historical split `Command` / `Settings`
/// action enum with a single flat [`EntryCall`] stream.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryDispatch {
    pub call: EntryCall,
    pub expected_revision: Option<u64>,
}

impl EntryDispatch {
    pub fn command(command: Command) -> Self {
        Self {
            call: EntryCall::Command(command),
            expected_revision: None,
        }
    }

    pub fn settings(expected_revision: Option<u64>, action: SettingsAction) -> Self {
        Self {
            call: EntryCall::Settings(action),
            expected_revision,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Refresh {
    Settings,
    SystemStatus,
    Workspaces,
    Windows,
    Notifications,
    DesktopEntries,
}

const ALL_SNAPSHOTS: [Refresh; 6] = [
    Refresh::Settings,
    Refresh::SystemStatus,
    Refresh::Workspaces,
    Refresh::Windows,
    Refresh::Notifications,
    Refresh::DesktopEntries,
];

enum Request {
    Refresh(Refresh),
    Act(EntryDispatch),
}

const LINK_REQUEST_QUEUE_CAPACITY: usize = 128;

/// The shell's handle for submitting actions.
pub struct Link {
    requests: mpsc::SyncSender<Request>,
}

impl Link {
    /// Start both link threads. They end when the shell drops its receiver.
    pub fn spawn(socket: PathBuf, events: WakeSender<LinkEvent>) -> io::Result<Link> {
        let (requests, inbox) = mpsc::sync_channel(LINK_REQUEST_QUEUE_CAPACITY);
        let command_socket = socket.clone();
        let command_events = events.clone();
        thread::Builder::new()
            .name("shell-command".into())
            .spawn(move || command_loop(&command_socket, &inbox, &command_events))?;
        let watch_socket = socket;
        let refresh = requests.clone();
        thread::Builder::new()
            .name("shell-watch".into())
            .spawn(move || watch_loop(&watch_socket, &refresh, &events))?;
        Ok(Link { requests })
    }

    pub fn act(&self, dispatch: EntryDispatch) {
        if let Err(mpsc::TrySendError::Full(_)) = self.requests.try_send(Request::Act(dispatch)) {
            log::warn!("shell: link command queue full; dropping action");
        }
    }
}

/// Connect through the built-in shell scope. Every link claims it:
/// authorization is fail-closed, so an anonymous connection observes
/// nothing, and the scope is what carries the window, workspace, output and
/// system observation the shell renders. `privileged` additionally requests
/// the `control` and `session` classes its command link acts with; the watch
/// link and the read-only fallback observe only.
fn connect(socket: &Path, privileged: bool) -> io::Result<Client> {
    let caps = if privileged {
        ConnectionCapabilities {
            query: true,
            control: true,
            session: true,
            ..ConnectionCapabilities::default()
        }
    } else {
        ConnectionCapabilities::QUERY
    };
    let client = Client::connect_scoped_with_timeout(
        socket,
        caps,
        tessera_protocol::LOCAL_SHELL_SCOPE,
        HANDSHAKE_TIMEOUT,
    )?;
    client.set_io_timeout(Some(REQUEST_TIMEOUT))?;
    Ok(client)
}

/// Whether a handshake failure is a standing refusal of the scope rather
/// than a transport problem worth retrying.
fn is_scope_refusal(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || error.to_string().contains("not available to this process")
}

/// Exponential backoff that resets once a connection succeeds.
struct Backoff(Duration);

impl Backoff {
    fn new() -> Self {
        Backoff(BACKOFF_START)
    }

    fn wait(&mut self) {
        thread::sleep(self.0);
        self.0 = (self.0 * 2).min(BACKOFF_MAX);
    }

    fn reset(&mut self) {
        self.0 = BACKOFF_START;
    }
}

enum Served {
    ShellClosed,
    Disconnected(io::Error),
}

fn command_loop(socket: &Path, inbox: &mpsc::Receiver<Request>, events: &WakeSender<LinkEvent>) {
    let mut backoff = Backoff::new();
    loop {
        let mut read_only = None;
        let connected = match connect(socket, true) {
            Err(error) if is_scope_refusal(&error) => {
                log::warn!("shell: running without the shell scope: {error}");
                read_only = Some(error.to_string());
                connect(socket, false)
            }
            other => other,
        };
        let mut client = match connected {
            Ok(client) => client,
            Err(error) => {
                log::debug!("shell: compositor link unavailable: {error}");
                backoff.wait();
                continue;
            }
        };
        backoff.reset();
        match serve(&mut client, read_only.as_deref(), inbox, events) {
            Served::ShellClosed => return,
            Served::Disconnected(error) => {
                log::debug!("shell: compositor link lost: {error}");
                backoff.wait();
            }
        }
    }
}

fn serve(
    client: &mut Client,
    read_only: Option<&str>,
    inbox: &mpsc::Receiver<Request>,
    events: &WakeSender<LinkEvent>,
) -> Served {
    // Everything may have changed while the link was down.
    for refresh in ALL_SNAPSHOTS {
        if let Err(served) = fetch(client, refresh, events) {
            return served;
        }
    }
    let mut renew_at = lease_deadline(client);
    loop {
        let wait = renew_at.map_or(IDLE_WAKE, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        let first = match inbox.recv_timeout(wait) {
            Ok(request) => Some(request),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Served::ShellClosed,
        };
        if renew_at.is_some_and(|deadline| Instant::now() >= deadline) {
            if let Err(error) = client.renew_lease(LEASE_TTL_MS) {
                return Served::Disconnected(error);
            }
            renew_at = lease_deadline(client);
        }
        // Actions keep their order; refreshes in the same burst coalesce
        // and run after them, so a refusal's snapshot follows the action.
        let mut refreshes = Vec::new();
        for request in first.into_iter().chain(inbox.try_iter()) {
            match request {
                Request::Refresh(refresh) => refreshes.push(refresh),
                Request::Act(action) => match act(client, read_only, action, events) {
                    Ok(touched) => refreshes.extend(touched),
                    Err(error) => return Served::Disconnected(error),
                },
            }
        }
        refreshes.sort();
        refreshes.dedup();
        for refresh in refreshes {
            if let Err(served) = fetch(client, refresh, events) {
                return served;
            }
        }
    }
}

/// Execute one unified entry dispatch. Returns the snapshots it may have
/// changed, or a transport failure.
fn act(
    client: &mut Client,
    read_only: Option<&str>,
    dispatch: EntryDispatch,
    events: &WakeSender<LinkEvent>,
) -> io::Result<Vec<Refresh>> {
    if let Some(reason) = read_only {
        let _ = events.send(LinkEvent::Refused(reason.to_owned()));
        return Ok(Vec::new());
    }
    let touched = match &dispatch.call {
        EntryCall::Command(Command::System { .. }) => vec![Refresh::SystemStatus],
        EntryCall::Command(Command::DismissNotification { .. }) => vec![Refresh::Notifications],
        EntryCall::Settings(_) => vec![Refresh::Settings],
        _ => Vec::new(),
    };
    let result = if client.protocol_version() >= tessera_protocol::UNIFIED_ENTRY_VERSION {
        client
            .invoke_entry_call(&dispatch.call, dispatch.expected_revision)
            .map(|_| ())
    } else {
        match dispatch.call {
            EntryCall::Command(command) => client.command(command),
            EntryCall::Settings(action) => client
                .apply_settings(dispatch.expected_revision, action)
                .map(|_receipt| ()),
            EntryCall::Query(_) => Ok(()),
        }
    };
    match result {
        Ok(()) => Ok(touched),
        Err(error) if is_transport_failure(&error) => Err(error),
        Err(refusal) => {
            log::warn!("shell: the compositor refused an action: {refusal}");
            let _ = events.send(LinkEvent::Refused(refusal.to_string()));
            Ok(touched)
        }
    }
}

fn fetch(
    client: &mut Client,
    refresh: Refresh,
    events: &WakeSender<LinkEvent>,
) -> Result<(), Served> {
    let event = match refresh {
        Refresh::Settings => client.settings().map(|s| LinkEvent::Settings(Box::new(s))),
        Refresh::SystemStatus => client
            .system_status()
            .map(|s| LinkEvent::SystemStatus(Box::new(s))),
        Refresh::Workspaces => client
            .workspaces()
            .map(|w| LinkEvent::Workspaces(Box::new(w))),
        Refresh::Windows => client.windows().and_then(|visible| {
            Ok(LinkEvent::Windows {
                visible,
                all: client.all_windows()?,
            })
        }),
        Refresh::Notifications => client.notifications().map(LinkEvent::Notifications),
        Refresh::DesktopEntries => {
            if client.protocol_version() >= tessera_protocol::UNIFIED_ENTRY_VERSION {
                client
                    .list_entries()
                    .map(|entries| LinkEvent::DesktopEntries(project_pivot_entries(&entries)))
            } else {
                Ok(LinkEvent::DesktopEntries(Vec::new()))
            }
        }
    };
    match event {
        Ok(event) => events.send(event).map_err(|_| Served::ShellClosed),
        Err(error) if is_transport_failure(&error) => Err(Served::Disconnected(error)),
        Err(error) => {
            // A refused query is not a broken link; the shell keeps its last
            // snapshot.
            log::debug!("shell: snapshot {refresh:?} unavailable: {error}");
            Ok(())
        }
    }
}

/// When to renew the session lease: halfway through its lifetime.
fn lease_deadline(client: &Client) -> Option<Instant> {
    client
        .lease()
        .filter(|lease| lease.renewable && lease.ttl_ms > 0)
        .map(|lease| Instant::now() + Duration::from_millis(lease.ttl_ms / 2))
}

fn watch_loop(socket: &Path, refresh: &mpsc::SyncSender<Request>, events: &WakeSender<LinkEvent>) {
    let mut backoff = Backoff::new();
    let ask = |wanted: Refresh| refresh.send(Request::Refresh(wanted)).is_ok();
    loop {
        let subscribed = connect(socket, false).and_then(|mut client| {
            // Events arrive only when something changes; block between them.
            client.set_io_timeout(None)?;
            client.subscribe()?;
            Ok(client)
        });
        let mut client = match subscribed {
            Ok(client) => {
                backoff.reset();
                // Anything that changed while the watcher was away.
                if !ALL_SNAPSHOTS.into_iter().all(ask) {
                    return;
                }
                client
            }
            Err(error) => {
                log::debug!("shell: event subscription unavailable: {error}");
                backoff.wait();
                continue;
            }
        };
        loop {
            let forwarded = match client.next_event() {
                Ok(Event::Notified { notification }) => events
                    .send(LinkEvent::Notified(Box::new(notification)))
                    .is_ok(),
                Ok(Event::NotificationsChanged { .. }) => ask(Refresh::Notifications),
                Ok(Event::SettingsChanged { .. }) => ask(Refresh::Settings),
                Ok(Event::SystemStatusChanged) => ask(Refresh::SystemStatus),
                Ok(Event::WorkspaceChanged) => ask(Refresh::Workspaces),
                Ok(Event::WindowsChanged) => ask(Refresh::Windows),
                Ok(Event::SpaceUseChanged { state }) => {
                    events.send(LinkEvent::SpaceUse(state)).is_ok()
                }
                Ok(_) => true,
                Err(error) => {
                    log::debug!("shell: event stream ended: {error}");
                    break;
                }
            };
            if !forwarded {
                return;
            }
        }
        backoff.wait();
    }
}

/// Project scope-filtered Unified Desktop Entries (`ListEntries`, ADR-0340)
/// into directly-invocable Pivot palette items.
fn project_pivot_entries(
    entries: &[tessera_protocol::EntryDescriptor],
) -> Vec<tessera_launch_services::DesktopEntrySpec> {
    let mut out = Vec::new();
    for entry in entries {
        if entry.kind != tessera_protocol::EntryKind::Action {
            continue;
        }
        let required_empty = entry
            .input_schema
            .get("required")
            .and_then(serde_json::Value::as_array)
            .is_none_or(Vec::is_empty);

        if required_empty {
            out.push(tessera_launch_services::DesktopEntrySpec {
                id: entry.id.clone(),
                domain: entry.domain.clone(),
                title: entry_display_title(&entry.id),
                summary: entry.summary.clone(),
                params_json: "{}".to_string(),
            });
            continue;
        }

        // Expand common binary/directional controls into one-keystroke Pivot actions.
        match entry.id.as_str() {
            "dnd.set" => {
                for (enabled, label) in [
                    (true, "Enable Do Not Disturb"),
                    (false, "Disable Do Not Disturb"),
                ] {
                    out.push(tessera_launch_services::DesktopEntrySpec {
                        id: entry.id.clone(),
                        domain: entry.domain.clone(),
                        title: label.to_string(),
                        summary: entry.summary.clone(),
                        params_json: format!(r#"{{"enabled":{enabled}}}"#),
                    });
                }
            }
            "network.set_wifi" => {
                for (enabled, label) in [(true, "Enable Wi-Fi"), (false, "Disable Wi-Fi")] {
                    out.push(tessera_launch_services::DesktopEntrySpec {
                        id: entry.id.clone(),
                        domain: entry.domain.clone(),
                        title: label.to_string(),
                        summary: entry.summary.clone(),
                        params_json: format!(r#"{{"enabled":{enabled}}}"#),
                    });
                }
            }
            "bluetooth.set_enabled" => {
                for (enabled, label) in [(true, "Enable Bluetooth"), (false, "Disable Bluetooth")] {
                    out.push(tessera_launch_services::DesktopEntrySpec {
                        id: entry.id.clone(),
                        domain: entry.domain.clone(),
                        title: label.to_string(),
                        summary: entry.summary.clone(),
                        params_json: format!(r#"{{"enabled":{enabled}}}"#),
                    });
                }
            }
            "workspace.switch_relative" => {
                for (dir, label) in [("prev", "Previous Workspace"), ("next", "Next Workspace")] {
                    out.push(tessera_launch_services::DesktopEntrySpec {
                        id: entry.id.clone(),
                        domain: entry.domain.clone(),
                        title: label.to_string(),
                        summary: entry.summary.clone(),
                        params_json: format!(r#"{{"direction":"{dir}"}}"#),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

fn entry_display_title(id: &str) -> String {
    id.split(['.', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
