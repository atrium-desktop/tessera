//! Supervision of the desktop shell process (ADR-0297).
//!
//! The supervisor owns one shell generation at a time. It creates the
//! generation's anonymous Wayland endpoint on the main loop, hands it to the
//! session child spawner, and reaps, restarts and stops the process without
//! waiting on it. Every decision is local to shell UI: a failing shell never
//! affects input, clients or presentation.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tessera_wayland::ShellLiveness;

use super::child_spawner::ChildSpawner;

/// The executable the supervisor starts, beside the compositor binary.
const SHELL_PROGRAM: &str = "tessera-shell";
/// A generation that survives this long is healthy; its later exit restarts
/// from the base backoff.
const CRASH_THRESHOLD: Duration = Duration::from_secs(20);
const RESTART_BACKOFF: Duration = Duration::from_millis(500);
const RESTART_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// How long a process whose connection is gone may take to exit on its own.
const ORPHAN_GRACE: Duration = Duration::from_secs(1);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const ACTIVE_PING_INTERVAL: Duration = Duration::from_secs(2);
const PING_INTERVAL: Duration = Duration::from_secs(10);
const PONG_TIMEOUT: Duration = Duration::from_secs(5);

/// The restart delay after `streak` consecutive failed generations:
/// exponential, capped, and retried indefinitely.
fn restart_delay(streak: u32) -> Duration {
    let factor = 1u32 << streak.saturating_sub(1).min(16);
    RESTART_BACKOFF
        .saturating_mul(factor)
        .min(RESTART_BACKOFF_MAX)
}

/// The Wayland endpoint operations the supervisor needs from the server.
pub(super) trait ShellEndpoint {
    fn connect_shell_client(&mut self) -> std::io::Result<UnixStream>;
    fn disconnect_shell_client(&mut self);
    fn shell_client_connected(&self) -> bool;
    fn shell_liveness(&self) -> ShellLiveness;
    fn ping_shell_client(&mut self) -> bool;
}

impl ShellEndpoint for tessera_wayland::Server {
    fn connect_shell_client(&mut self) -> std::io::Result<UnixStream> {
        tessera_wayland::Server::connect_shell_client(self)
    }

    fn disconnect_shell_client(&mut self) {
        tessera_wayland::Server::disconnect_shell_client(self);
    }

    fn shell_client_connected(&self) -> bool {
        tessera_wayland::Server::shell_client_connected(self)
    }

    fn shell_liveness(&self) -> ShellLiveness {
        tessera_wayland::Server::shell_liveness(self)
    }

    fn ping_shell_client(&mut self) -> bool {
        tessera_wayland::Server::ping_shell_client(self)
    }
}

/// How one generation is started; the production launcher execs the sibling
/// `tessera-shell`, tests substitute their own.
pub(super) type Launcher = fn(UnixStream) -> std::io::Result<Child>;

pub(super) struct ShellProcess {
    spawner: ChildSpawner,
    launcher: Launcher,
    spawning: bool,
    child: Option<Child>,
    spawned_at: Option<Instant>,
    restart_at: Instant,
    /// Set when the connection is gone but the process is still alive.
    orphaned_at: Option<Instant>,
    probe_at: Option<Instant>,
    pong_by: Option<Instant>,
    streak: u32,
}

impl ShellProcess {
    pub(super) fn new(spawner: ChildSpawner) -> Self {
        Self::with_launcher(spawner, launch)
    }

    pub(super) fn with_launcher(spawner: ChildSpawner, launcher: Launcher) -> Self {
        Self {
            spawner,
            launcher,
            spawning: false,
            child: None,
            spawned_at: None,
            restart_at: Instant::now(),
            orphaned_at: None,
            probe_at: None,
            pong_by: None,
            streak: 0,
        }
    }

    /// Reap, retire and restart. Called once per loop iteration; never
    /// blocks.
    pub(super) fn maintain(&mut self, server: &mut impl ShellEndpoint) {
        let now = Instant::now();
        if self.spawning
            && let Some(result) = self.spawner.poll()
        {
            self.spawning = false;
            match result {
                Ok(child) => {
                    log::info!("shell: started tessera-shell (pid {})", child.id());
                    self.spawned_at = Some(now);
                    self.probe_at = Some(now + STARTUP_TIMEOUT);
                    self.child = Some(child);
                }
                Err(error) => {
                    server.disconnect_shell_client();
                    self.failed(now, &format!("could not start {SHELL_PROGRAM}: {error}"));
                }
            }
        }
        let exited = self
            .child
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten());
        if let Some(status) = exited {
            self.child = None;
            self.orphaned_at = None;
            self.probe_at = None;
            self.pong_by = None;
            // Retire the generation now rather than when its socket's EOF is
            // dispatched: its panel, reservation and focus go first.
            server.disconnect_shell_client();
            let healthy = self
                .spawned_at
                .take()
                .is_some_and(|at| now.saturating_duration_since(at) >= CRASH_THRESHOLD);
            if healthy {
                self.streak = 0;
            }
            self.failed(now, &format!("{SHELL_PROGRAM} exited ({status})"));
        }
        if self.child.is_some() && server.shell_client_connected() {
            self.check_liveness(server, now);
        }
        // A live process whose connection the server closed (a protocol
        // error, or a replacement) is no longer a shell; it gets a short
        // grace to exit and is then killed.
        if let Some(child) = self.child.as_mut() {
            if server.shell_client_connected() {
                self.orphaned_at = None;
            } else {
                let since = *self.orphaned_at.get_or_insert(now);
                self.pong_by = None;
                self.probe_at = None;
                if now.saturating_duration_since(since) >= ORPHAN_GRACE {
                    self.orphaned_at = Some(now);
                    log::warn!("shell: killing tessera-shell after its connection closed");
                    let _ = child.kill();
                }
            }
        }
        if self.child.is_none() && !self.spawning && now >= self.restart_at {
            self.spawn(server);
        }
    }

    fn check_liveness(&mut self, server: &mut impl ShellEndpoint, now: Instant) {
        let status = server.shell_liveness();
        if status == ShellLiveness::Awaiting {
            if self.pong_by.is_some_and(|deadline| now >= deadline) {
                log::warn!("shell: tessera-shell did not answer its heartbeat");
                server.disconnect_shell_client();
            }
            return;
        }

        if self.pong_by.take().is_some() {
            self.probe_at = Some(now + PING_INTERVAL);
            return;
        }
        let probe_due = self.probe_at.is_some_and(|deadline| now >= deadline);
        if status == ShellLiveness::Unbound {
            if probe_due {
                log::warn!("shell: tessera-shell did not create a panel before its deadline");
                server.disconnect_shell_client();
            }
        } else {
            let interval = if status == ShellLiveness::Engaged {
                ACTIVE_PING_INTERVAL
            } else {
                PING_INTERVAL
            };
            let at = self.probe_at.get_or_insert(now);
            *at = (*at).min(now + interval);
            if now < *at || !server.ping_shell_client() {
                return;
            }
            self.probe_at = None;
            self.pong_by = Some(now + PONG_TIMEOUT);
        }
    }

    /// Earliest supervision deadline, including when the desktop is idle.
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        if self.child.is_none() && !self.spawning {
            return Some(self.restart_at);
        }
        self.pong_by
            .or(self.probe_at)
            .or(self.orphaned_at.map(|since| since + ORPHAN_GRACE))
    }

    fn spawn(&mut self, server: &mut impl ShellEndpoint) {
        let stream = match server.connect_shell_client() {
            Ok(stream) => stream,
            Err(error) => {
                self.failed(
                    Instant::now(),
                    &format!("could not create the shell endpoint: {error}"),
                );
                return;
            }
        };
        let launcher = self.launcher;
        match self.spawner.submit(move || launcher(stream)) {
            Ok(()) => self.spawning = true,
            Err(error) => {
                server.disconnect_shell_client();
                self.failed(
                    Instant::now(),
                    &format!("could not queue {SHELL_PROGRAM}: {error}"),
                );
            }
        }
    }

    fn failed(&mut self, now: Instant, reason: &str) {
        self.streak = self.streak.saturating_add(1);
        let delay = restart_delay(self.streak);
        log::warn!(
            "shell: {reason}; restarting in {delay:?} (consecutive failure {})",
            self.streak
        );
        self.restart_at = now + delay;
    }
}

impl Drop for ShellProcess {
    fn drop(&mut self) {
        // The connection closes with the server; the process may not outlive
        // the session.
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The dock edge input policy follows: the shell's report, else the
/// configured edge.
pub(super) fn dock_edge(
    config: Option<&tessera_config::Config>,
    reported: Option<tessera_wayland::ShellDock>,
) -> tessera_desktop::dock::DockPosition {
    use tessera_desktop::dock::DockPosition;
    use tessera_wayland::ShellDockEdge;
    match reported.map(|dock| dock.edge) {
        Some(ShellDockEdge::Top) => DockPosition::Top,
        Some(ShellDockEdge::Bottom) => DockPosition::Bottom,
        Some(ShellDockEdge::Left) => DockPosition::Left,
        Some(ShellDockEdge::Right) => DockPosition::Right,
        None => config.map(|c| c.dock.position).unwrap_or_default(),
    }
}

/// The hot-zone policy for the current dock edge.
pub(super) fn hot_zone_policy(
    config: Option<&tessera_config::Config>,
    reported: Option<tessera_wayland::ShellDock>,
) -> tessera_desktop::hot_zone::HotZonePolicy {
    let edge = dock_edge(config, reported);
    config.map_or_else(
        || tessera_desktop::hot_zone::HotZonePolicy::with_dock_position(edge),
        |c| c.hot_zones.resolve(edge),
    )
}

/// The wire slot of a hot zone.
pub(super) fn hot_zone_slot(
    slot: tessera_desktop::hot_zone::HotZoneSlot,
) -> tessera_wayland::ShellHotZoneSlot {
    use tessera_desktop::hot_zone::HotZoneSlot;
    use tessera_wayland::ShellHotZoneSlot as Wire;
    match slot {
        HotZoneSlot::Top => Wire::Top,
        HotZoneSlot::Bottom => Wire::Bottom,
        HotZoneSlot::Left => Wire::Left,
        HotZoneSlot::Right => Wire::Right,
        HotZoneSlot::TopLeft => Wire::TopLeft,
        HotZoneSlot::TopRight => Wire::TopRight,
        HotZoneSlot::BottomLeft => Wire::BottomLeft,
        HotZoneSlot::BottomRight => Wire::BottomRight,
    }
}

/// Dismiss the sheet grab without affecting Pivot. Targeted close commands
/// can arrive after a switch, so each addresses only its own surface.
pub(super) fn close_sheets(server: &mut tessera_wayland::Server) {
    use tessera_wayland::{ShellCommand, ShellPresentMode, ShellSurface};
    for surface in [ShellSurface::ControlCenter, ShellSurface::Notifications] {
        server.send_shell_command(&ShellCommand::Present {
            surface,
            mode: ShellPresentMode::Close,
        });
    }
}

/// Toggle the compositor's overview. Opening it closes the shell's sheets,
/// which the overview's scene would otherwise hide while they keep the
/// keyboard.
pub(super) fn toggle_overview(
    shell: &mut tessera_shell::Shell,
    server: &mut tessera_wayland::Server,
) {
    if !shell.overview_active() {
        close_sheets(server);
        server.send_shell_command(&tessera_wayland::ShellCommand::Present {
            surface: tessera_wayland::ShellSurface::Pivot,
            mode: tessera_wayland::ShellPresentMode::Close,
        });
    }
    shell.toggle_overview();
}

/// Address a shell surface. Anything but a close first retires the overview,
/// so the surface is not opened beneath a presentation that hides it.
pub(super) fn present_shell_surface(
    shell: &mut tessera_shell::Shell,
    server: &mut tessera_wayland::Server,
    surface: tessera_wayland::ShellSurface,
    mode: tessera_wayland::ShellPresentMode,
) {
    if mode != tessera_wayland::ShellPresentMode::Close && shell.overview_active() {
        shell.toggle_overview();
    }
    server.send_shell_command(&tessera_wayland::ShellCommand::Present { surface, mode });
}

impl super::CompositorRuntime<'_> {
    /// Edge space withheld from the work area: compositor chrome's own
    /// reservation plus the shell panel's (ADR-0297).
    pub(super) fn work_area_reserved(&self) -> tessera_shell::component::Reserved {
        let chrome = self.shell.reserved();
        let panel = self.server.shell_reservation();
        tessera_shell::component::Reserved {
            top: chrome.top + panel.top,
            right: chrome.right + panel.right,
            bottom: chrome.bottom + panel.bottom,
            left: chrome.left + panel.left,
        }
    }

    /// Execute what the shell asked of the compositor since the last
    /// iteration. A lock goes through the same path as the key binding; a
    /// power transition waits behind the compositor's consent prompt.
    pub(super) fn execute_shell_requests(&mut self) {
        use tessera_desktop::system::SystemAction;
        use tessera_wayland::{ShellRequest, ShellSessionAction};
        for _ in 0..super::frame_mailbox::PER_ITERATION {
            let Some(request) = self.server.next_shell_request() else {
                break;
            };
            match request {
                ShellRequest::Session(ShellSessionAction::Lock) => self.idle_process.lock_now(),
                ShellRequest::OpenScreenshotSelector => {
                    let cursor = Self::capture_cursor_state_parts(
                        self.input_acc.cursor,
                        self.input_acc.display_size,
                        self.server,
                        &self.shell,
                    );
                    self.capture.screenshot_freeze.request_open(Some(cursor));
                }
                ShellRequest::Session(ShellSessionAction::Suspend) => {
                    self.prompts
                        .system_confirm_requests
                        .push(SystemAction::Suspend);
                }
                ShellRequest::Session(ShellSessionAction::Reboot) => {
                    self.prompts
                        .system_confirm_requests
                        .push(SystemAction::Reboot);
                }
                ShellRequest::Session(ShellSessionAction::PowerOff) => {
                    self.prompts
                        .system_confirm_requests
                        .push(SystemAction::PowerOff);
                }
            }
        }
        if self.server.has_shell_requests() {
            super::capture::signal_completion(&self.capture.capture_worker.wake_handle());
        }
    }

    /// Follow the shell's dock: its edge places the dock hot zone, a shown
    /// dock stands that zone down, and its tiles are where minimizing
    /// windows fly (ADR-0297).
    pub(super) fn sync_shell_dock(&mut self) {
        let dock = self.server.shell_dock();
        if dock != self.last_shell_dock {
            let edge_changed =
                dock.map(|dock| dock.edge) != self.last_shell_dock.map(|dock| dock.edge);
            self.last_shell_dock = dock;
            if edge_changed {
                self.shell
                    .set_hot_zones(hot_zone_policy(self.config.as_ref(), dock));
                if self
                    .config
                    .as_ref()
                    .is_none_or(|c| c.hot_zones.bindings.is_none())
                {
                    self.publish_settings();
                }
            }
            self.shell
                .set_dock_expanded_elsewhere(dock.is_some_and(|dock| dock.expanded));
        }
        self.shell
            .set_immersive_elsewhere(self.server.shell_immersive());
        let targets = self.server.shell_minimize_targets();
        self.server.set_minimize_targets(targets);
    }

    /// Hide the shell panel while compositor-owned chrome owns the output:
    /// an exclusive presentation, a modal prompt, the overview or a picker.
    pub(super) fn sync_shell_suppression(&mut self) {
        let suppressed = self.shell.modal_or_exclusive_active()
            || self.shell.overview_active()
            || self.shell.screenshot_active();
        self.server.set_shell_suppressed(suppressed);
    }
}

/// Exec the sibling `tessera-shell` with `stream` as its `WAYLAND_SOCKET`.
fn launch(stream: UnixStream) -> std::io::Result<Child> {
    let program = super::session::trusted_sibling_program(SHELL_PROGRAM)?;
    spawn_with_endpoint(Command::new(program), stream)
}

/// Spawn `command` as a shell generation holding `stream`.
fn spawn_with_endpoint(mut command: Command, stream: UnixStream) -> std::io::Result<Child> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // The panel endpoint is the only connection the shell may use; a
        // public `WAYLAND_DISPLAY` would give it a second, ordinary one.
        .env_remove("WAYLAND_DISPLAY");
    super::session::configure_supervised_child(&mut command, super::session::SUPERVISED_UI_NICE);
    super::session::inherit_wayland_socket(&mut command, stream.as_raw_fd());
    let child = command.spawn();
    // The parent's copy closes here; the child holds the only other end.
    drop(stream);
    child
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::sync::Arc;

    struct Endpoint {
        connected: bool,
        liveness: ShellLiveness,
        connects: u32,
        disconnects: u32,
        peers: Vec<UnixStream>,
    }

    impl Endpoint {
        fn new() -> Self {
            Self {
                connected: false,
                liveness: ShellLiveness::Idle,
                connects: 0,
                disconnects: 0,
                peers: Vec::new(),
            }
        }
    }

    impl ShellEndpoint for Endpoint {
        fn connect_shell_client(&mut self) -> std::io::Result<UnixStream> {
            let (ours, theirs) = UnixStream::pair()?;
            self.peers.push(ours);
            self.connected = true;
            self.connects += 1;
            Ok(theirs)
        }

        fn disconnect_shell_client(&mut self) {
            if self.connected {
                self.disconnects += 1;
            }
            self.connected = false;
        }

        fn shell_client_connected(&self) -> bool {
            self.connected
        }

        fn shell_liveness(&self) -> ShellLiveness {
            self.liveness
        }

        fn ping_shell_client(&mut self) -> bool {
            self.liveness = ShellLiveness::Awaiting;
            true
        }
    }

    fn spawner() -> ChildSpawner {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        ChildSpawner::new(Arc::new(unsafe { OwnedFd::from_raw_fd(fd) })).unwrap()
    }

    /// Drive `maintain` until `done` holds or the deadline passes.
    fn drive(
        process: &mut ShellProcess,
        endpoint: &mut Endpoint,
        done: impl Fn(&ShellProcess, &Endpoint) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(process, endpoint) {
            assert!(Instant::now() < deadline, "supervisor did not converge");
            process.maintain(endpoint);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The child reports whether it inherited a live `WAYLAND_SOCKET` and no
    /// `WAYLAND_DISPLAY`, then exits.
    fn probe(stream: UnixStream) -> std::io::Result<Child> {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(
                r#"[ -z "$WAYLAND_DISPLAY" ] && [ -n "$WAYLAND_SOCKET" ] && printf ok >&"$WAYLAND_SOCKET""#,
            )
            .env("WAYLAND_DISPLAY", "public-0");
        spawn_with_endpoint(command, stream)
    }

    fn sleeper(stream: UnixStream) -> std::io::Result<Child> {
        let child = Command::new("/bin/sleep").arg("30").spawn();
        drop(stream);
        child
    }

    #[test]
    fn shell_client_inherits_only_its_endpoint() {
        use std::io::Read;

        let (mut peer, endpoint) = UnixStream::pair().unwrap();
        let mut child = probe(endpoint).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut written = String::new();
        peer.read_to_string(&mut written).unwrap();
        let status = child.wait().unwrap();
        assert!(status.success(), "{status}");
        assert_eq!(written, "ok");
    }

    #[test]
    fn shell_client_exit_retires_the_generation_and_restarts_with_backoff() {
        let mut endpoint = Endpoint::new();
        let mut process = ShellProcess::with_launcher(spawner(), |stream| {
            let child = Command::new("/bin/true").spawn();
            drop(stream);
            child
        });
        drive(&mut process, &mut endpoint, |_, endpoint| {
            endpoint.disconnects >= 1
        });
        assert_eq!(process.streak, 1);
        let first_restart = process.next_deadline().expect("waiting to restart");
        assert!(first_restart > Instant::now() - Duration::from_millis(1));
        drive(&mut process, &mut endpoint, |_, endpoint| {
            endpoint.disconnects >= 2
        });
        assert_eq!(endpoint.connects, 2);
        assert!(process.streak >= 2);
        assert!(restart_delay(process.streak) > restart_delay(1));
    }

    #[test]
    fn shell_client_whose_connection_closed_is_killed_after_a_grace() {
        let mut endpoint = Endpoint::new();
        let mut process = ShellProcess::with_launcher(spawner(), sleeper);
        drive(&mut process, &mut endpoint, |process, _| {
            process.child.is_some()
        });
        // The server dropped the connection (e.g. a protocol error).
        endpoint.connected = false;
        drive(&mut process, &mut endpoint, |process, _| {
            process.child.is_none()
        });
        assert_eq!(endpoint.connects, 1);
    }

    #[test]
    fn unanswered_heartbeat_retires_and_replaces_the_shell_client() {
        let mut endpoint = Endpoint::new();
        let mut process = ShellProcess::with_launcher(spawner(), sleeper);
        drive(&mut process, &mut endpoint, |process, _| {
            process.child.is_some()
        });

        process.probe_at = Some(Instant::now());
        process.maintain(&mut endpoint);
        assert_eq!(endpoint.liveness, ShellLiveness::Awaiting);
        assert!(process.pong_by.is_some());

        endpoint.liveness = ShellLiveness::Idle;
        process.maintain(&mut endpoint);
        assert!(process.pong_by.is_none());
        assert!(endpoint.connected);

        process.probe_at = Some(Instant::now());
        process.maintain(&mut endpoint);
        process.pong_by = Some(Instant::now());
        process.maintain(&mut endpoint);
        assert!(!endpoint.connected);
        assert_eq!(endpoint.disconnects, 1);

        process.orphaned_at = Some(Instant::now() - ORPHAN_GRACE);
        endpoint.liveness = ShellLiveness::Idle;
        drive(&mut process, &mut endpoint, |process, endpoint| {
            endpoint.connects == 2 && process.child.is_some()
        });
        assert!(endpoint.connected);
        assert!(process.pong_by.is_none());
    }

    #[test]
    fn shell_client_is_terminated_with_the_supervisor() {
        let mut endpoint = Endpoint::new();
        let mut process = ShellProcess::with_launcher(spawner(), sleeper);
        drive(&mut process, &mut endpoint, |process, _| {
            process.child.is_some()
        });
        let pid = process.child.as_ref().unwrap().id() as libc::pid_t;
        drop(process);
        // The child was reaped: signalling its pid now fails.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }

    #[test]
    fn restart_backoff_is_exponential_and_capped() {
        assert_eq!(restart_delay(1), RESTART_BACKOFF);
        assert_eq!(restart_delay(2), RESTART_BACKOFF * 2);
        assert_eq!(restart_delay(40), RESTART_BACKOFF_MAX);
    }
}
