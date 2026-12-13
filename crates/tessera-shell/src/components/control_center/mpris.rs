//! Minimal MPRIS bridge for the Control Center's now-playing card.
//!
//! The render thread never touches D-Bus. A blocking worker periodically
//! selects the active `org.mpris.MediaPlayer2.*` name, publishes a compact
//! snapshot, and dispatches transport commands received over `mpsc`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use super::artwork::Artwork;
use tessera_dbus::{Connection, Proxy, Value, fdo};

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

/// Immutable data consumed by the render frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct MediaSnapshot {
    pub available: bool,
    pub playing: bool,
    pub identity: String,
    pub desktop_entry: String,
    pub player: String,
    pub art: Option<Arc<tessera_assets::RasterImage>>,
    pub can_play_pause: bool,
    pub title: String,
    pub artist: String,
    pub can_previous: bool,
    pub can_next: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaCommand {
    Previous,
    PlayPause,
    Next,
}

/// Render/command handle. Dropping its sender shuts the worker down after
/// the bounded receive timeout.
pub(super) struct MediaHandle {
    snapshot: Arc<Mutex<MediaSnapshot>>,
    commands: mpsc::SyncSender<MediaCommand>,
}

const MPRIS_COMMAND_QUEUE_CAPACITY: usize = 32;

impl MediaHandle {
    pub fn snapshot(&self) -> MediaSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn send(&self, command: MediaCommand) {
        let _ = self.commands.try_send(command);
    }

    /// A controllable media handle standing in for a session bus in tests.
    #[cfg(test)]
    pub fn mock() -> Self {
        let (commands, rx) = mpsc::sync_channel(MPRIS_COMMAND_QUEUE_CAPACITY);
        let snapshot = Arc::new(Mutex::new(MediaSnapshot {
            available: true,
            playing: true,
            identity: "Synthesizer".to_string(),
            title: "Resonance".to_string(),
            artist: "HOME".to_string(),
            can_previous: true,
            can_next: true,
            can_play_pause: true,
            ..Default::default()
        }));
        let worker_snap = Arc::clone(&snapshot);
        let _ = thread::Builder::new()
            .name("mpris-mock-worker".to_string())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    let mut st = worker_snap.lock().unwrap_or_else(|e| e.into_inner());
                    match cmd {
                        MediaCommand::PlayPause => st.playing = !st.playing,
                        MediaCommand::Next => {
                            st.title = "Sunlight".to_string();
                            st.artist = "Kavinsky".to_string();
                        }
                        MediaCommand::Previous => {
                            st.title = "Resonance".to_string();
                            st.artist = "HOME".to_string();
                        }
                    }
                }
            });
        Self { snapshot, commands }
    }
}

pub(super) fn spawn(wake: impl Fn() + Send + 'static) -> Option<MediaHandle> {
    let connection = match Connection::session() {
        Ok(connection) => connection,
        Err(error) => {
            log::info!("mpris: no session bus ({error}); media card is read-only empty state");
            return None;
        }
    };
    let snapshot = Arc::new(Mutex::new(MediaSnapshot::default()));
    let (commands, receiver) = mpsc::sync_channel(MPRIS_COMMAND_QUEUE_CAPACITY);
    let worker_snapshot = Arc::clone(&snapshot);
    let spawned = thread::Builder::new()
        .name("mpris-control-center".to_string())
        .spawn(move || worker_loop(connection, worker_snapshot, receiver, wake));
    if let Err(error) = spawned {
        log::warn!("mpris: could not spawn worker ({error})");
        return None;
    }
    Some(MediaHandle { snapshot, commands })
}

fn worker_loop(
    connection: Connection,
    snapshot: Arc<Mutex<MediaSnapshot>>,
    receiver: mpsc::Receiver<MediaCommand>,
    wake: impl Fn(),
) {
    let mut art = Artwork::default();
    let mut refresh = || refresh(&connection, &snapshot, &mut art, &wake);
    let mut destination = refresh();
    loop {
        match receiver.recv_timeout(Duration::from_millis(750)) {
            Ok(command) => {
                if destination.is_none() {
                    destination = refresh();
                }
                if let Some(name) = destination.as_deref() {
                    invoke(&connection, name, command);
                }
                destination = refresh();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                destination = refresh();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Publish the highest-priority player and return the bus name used for
/// subsequent commands. Playing beats paused/stopped; otherwise stable bus
/// order prevents the card from jumping between idle players.
fn refresh(
    connection: &Connection,
    shared: &Mutex<MediaSnapshot>,
    art: &mut Artwork,
    wake: &impl Fn(),
) -> Option<String> {
    let Ok(mut names) = fdo::list_names(connection) else {
        return None;
    };
    names.sort();

    let mut selected: Option<(String, MediaSnapshot, String)> = None;
    for name in names {
        let name = name.as_str();
        if !name.starts_with(MPRIS_PREFIX) {
            continue;
        }
        let Some((candidate, uri)) = read_player(connection, name) else {
            continue;
        };
        let replace = selected
            .as_ref()
            .is_none_or(|(_, current, _)| candidate.playing && !current.playing);
        if replace {
            selected = Some((name.to_string(), candidate, uri));
        }
        if selected
            .as_ref()
            .is_some_and(|(_, player, _)| player.playing)
        {
            break;
        }
    }

    let (destination, mut next, uri) = selected
        .map(|(name, snapshot, uri)| (Some(name), snapshot, uri))
        .unwrap_or_default();
    next.art = art.resolve(&uri);
    let mut current = shared.lock().unwrap_or_else(|e| e.into_inner());
    if *current != next {
        *current = next;
        drop(current);
        wake();
    }
    destination
}

fn read_player(connection: &Connection, destination: &str) -> Option<(MediaSnapshot, String)> {
    let player = Proxy::new(connection, destination, MPRIS_PATH, PLAYER_IFACE);
    let playback_status: String = player.get_property("PlaybackStatus").ok()?;
    let metadata: HashMap<String, Value> = player.get_property("Metadata").unwrap_or_default();
    let root = Proxy::new(connection, destination, MPRIS_PATH, ROOT_IFACE);
    let identity = root
        .get_property::<String>("Identity")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            destination
                .strip_prefix(MPRIS_PREFIX)
                .unwrap_or(destination)
                .to_string()
        });

    let playing = playback_status == "Playing";
    let art_uri = metadata_string(&metadata, "mpris:artUrl").unwrap_or_default();
    Some((
        MediaSnapshot {
            available: true,
            playing,
            can_play_pause: player
                .get_property(if playing { "CanPause" } else { "CanPlay" })
                .unwrap_or(true),
            desktop_entry: root.get_property("DesktopEntry").unwrap_or_default(),
            player: destination
                .trim_start_matches(MPRIS_PREFIX)
                .split('.')
                .next()
                .unwrap_or_default()
                .to_owned(),
            art: None,
            identity,
            title: metadata_string(&metadata, "xesam:title").unwrap_or_default(),
            artist: metadata_artists(&metadata).join(", "),
            can_previous: player.get_property("CanGoPrevious").unwrap_or(false),
            can_next: player.get_property("CanGoNext").unwrap_or(false),
        },
        art_uri,
    ))
}

fn invoke(connection: &Connection, destination: &str, command: MediaCommand) {
    let player = Proxy::new(connection, destination, MPRIS_PATH, PLAYER_IFACE);
    let method = match command {
        MediaCommand::Previous => "Previous",
        MediaCommand::PlayPause => "PlayPause",
        MediaCommand::Next => "Next",
    };
    if let Err(error) = player.call::<_, ()>(method, &()) {
        log::debug!("mpris: {method} on {destination} failed: {error}");
    }
}

fn metadata_string(metadata: &HashMap<String, Value>, key: &str) -> Option<String> {
    metadata.get(key)?.as_str().map(str::to_string)
}

fn metadata_artists(metadata: &HashMap<String, Value>) -> Vec<String> {
    let Some(value) = metadata.get("xesam:artist") else {
        return Vec::new();
    };
    match value.unwrap_variant() {
        Value::Array(_, values) => values
            .iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}
