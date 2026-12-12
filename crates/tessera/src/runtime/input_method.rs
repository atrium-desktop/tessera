//! Supervision of the configured Wayland input-method daemon (ADR-0307).
//!
//! The supervisor owns at most one input-method generation at a time. It
//! creates a dedicated pre-authenticated Wayland endpoint on the main loop
//! (`Principal::component("tessera-input-method")`, permitted strictly
//! `Action::InputInject`), hands the peer descriptor to the configured daemon
//! via `WAYLAND_SOCKET` without `WAYLAND_DISPLAY`, and reaps, restarts, and
//! cleanly stops the process without blocking the frame loop.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::child_spawner::ChildSpawner;

/// A generation that survives this long is healthy; a later exit resets the
/// restart backoff.
const CRASH_THRESHOLD: Duration = Duration::from_secs(20);
const RESTART_BACKOFF: Duration = Duration::from_millis(500);
const RESTART_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Grace period after sending `SIGTERM` before escalating to `SIGKILL`,
/// allowing IME engines such as Rime to flush user dictionaries cleanly.
const STOP_GRACE: Duration = Duration::from_secs(1);
/// Short reap cadence used exclusively while a retiring generation is exiting
/// so replacements launch promptly after `SIGTERM` without polling at idle.
const REAP_POLL: Duration = Duration::from_millis(25);

fn restart_delay(streak: u32) -> Duration {
    let factor = 1u32 << streak.saturating_sub(1).min(16);
    RESTART_BACKOFF
        .saturating_mul(factor)
        .min(RESTART_BACKOFF_MAX)
}

/// The Wayland endpoint operations the supervisor needs from the server.
pub(super) trait InputMethodEndpoint {
    fn connect_input_method_client(&mut self) -> std::io::Result<UnixStream>;
    fn disconnect_input_method_client(&mut self);
    fn input_method_client_connected(&self) -> bool;
    fn session_locked(&self) -> bool;
}

impl InputMethodEndpoint for tessera_wayland::Server {
    fn connect_input_method_client(&mut self) -> std::io::Result<UnixStream> {
        tessera_wayland::Server::connect_input_method_client(self)
    }

    fn disconnect_input_method_client(&mut self) {
        tessera_wayland::Server::disconnect_input_method_client(self);
    }

    fn input_method_client_connected(&self) -> bool {
        tessera_wayland::Server::input_method_client_connected(self)
    }

    fn session_locked(&self) -> bool {
        tessera_wayland::Server::session_locked(self)
    }
}

/// How one generation is started; production execs the configured command with
/// `WAYLAND_SOCKET`, tests substitute their own launcher.
pub(super) type Launcher = fn(&[String], UnixStream) -> std::io::Result<Child>;

struct StoppingChild {
    child: Child,
    since: Instant,
    killed: bool,
}

pub(super) struct InputMethodProcess {
    spawner: ChildSpawner,
    launcher: Launcher,
    desired_command: Option<Vec<String>>,
    active_command: Option<Vec<String>>,
    spawning: bool,
    /// Set when `reconfigure` disconnects an in-flight spawn's endpoint so
    /// even an `A -> B -> A` toggle mid-spawn retires the disconnected child.
    spawn_retired: bool,
    child: Option<Child>,
    spawned_at: Option<Instant>,
    restart_at: Instant,
    stopping: Vec<StoppingChild>,
    streak: u32,
}

impl InputMethodProcess {
    pub(super) fn new(desired_command: Option<Vec<String>>, spawner: ChildSpawner) -> Self {
        Self::with_launcher(desired_command, spawner, launch)
    }

    pub(super) fn with_launcher(
        desired_command: Option<Vec<String>>,
        spawner: ChildSpawner,
        launcher: Launcher,
    ) -> Self {
        Self {
            spawner,
            launcher,
            desired_command,
            active_command: None,
            spawning: false,
            spawn_retired: false,
            child: None,
            spawned_at: None,
            restart_at: Instant::now(),
            stopping: Vec::new(),
            streak: 0,
        }
    }

    /// Update the desired command on live configuration reload.
    ///
    /// Unchanged configuration is a no-op so unrelated edits never disturb an
    /// active composition session. Changing or disabling the command retires
    /// the running generation with `SIGTERM` and waits for it to exit before
    /// launching any replacement.
    pub(super) fn reconfigure(
        &mut self,
        desired_command: Option<Vec<String>>,
        server: &mut impl InputMethodEndpoint,
    ) {
        if self.desired_command == desired_command {
            return;
        }
        let now = Instant::now();
        self.desired_command = desired_command;
        self.streak = 0;
        self.restart_at = now;
        server.disconnect_input_method_client();
        self.spawned_at = None;
        if self.spawning {
            self.spawn_retired = true;
        }
        if let Some(child) = self.child.take() {
            let program = self
                .active_command
                .as_deref()
                .and_then(|argv| argv.first())
                .map(String::as_str)
                .unwrap_or("input-method");
            log::info!(
                "input_method: stopping {program} (pid {}) due to configuration change",
                child.id()
            );
            self.begin_stopping(child, now);
        }
        if !self.spawning {
            self.active_command = None;
        }
    }

    /// Reap, retire, and restart. Called once per main-loop iteration; never
    /// blocks.
    pub(super) fn maintain(&mut self, server: &mut impl InputMethodEndpoint) {
        let now = Instant::now();
        self.maintain_stopping(now);

        if self.spawning
            && let Some(result) = self.spawner.poll()
        {
            self.spawning = false;
            let retired = std::mem::take(&mut self.spawn_retired);
            let stale = retired || self.active_command != self.desired_command;
            match result {
                Ok(child) if stale => {
                    log::info!(
                        "input_method: retiring stale generation (pid {}) after reconfiguration",
                        child.id()
                    );
                    server.disconnect_input_method_client();
                    self.active_command = None;
                    self.begin_stopping(child, now);
                }
                Ok(child) => {
                    let program = self
                        .active_command
                        .as_deref()
                        .and_then(|argv| argv.first())
                        .map(String::as_str)
                        .unwrap_or("input-method");
                    log::info!("input_method: started {program} (pid {})", child.id());
                    self.spawned_at = Some(now);
                    self.child = Some(child);
                }
                Err(error) => {
                    let program = self
                        .active_command
                        .as_deref()
                        .and_then(|argv| argv.first())
                        .map(String::as_str)
                        .unwrap_or("input-method")
                        .to_owned();
                    server.disconnect_input_method_client();
                    self.active_command = None;
                    if !stale {
                        self.failed(now, &format!("could not start {program}: {error}"));
                    }
                }
            }
        }

        let exited = self
            .child
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten());
        if let Some(status) = exited {
            let program = self
                .active_command
                .take()
                .and_then(|argv| argv.into_iter().next())
                .unwrap_or_else(|| "input-method".to_owned());
            self.child = None;
            server.disconnect_input_method_client();
            let healthy = self
                .spawned_at
                .take()
                .is_some_and(|at| now.saturating_duration_since(at) >= CRASH_THRESHOLD);
            if healthy {
                self.streak = 0;
            }
            if self.desired_command.is_some() {
                self.failed(now, &format!("{program} exited ({status})"));
            }
        }

        // A live process whose Wayland connection closed is no longer bound to
        // a seat. Retire it through the unified `stopping` state machine
        // (`SIGTERM` -> `STOP_GRACE` -> `SIGKILL` -> reap) and apply backoff.
        if !server.input_method_client_connected()
            && let Some(child) = self.child.take()
        {
            let program = self
                .active_command
                .take()
                .and_then(|argv| argv.into_iter().next())
                .unwrap_or_else(|| "input-method".to_owned());
            let healthy = self
                .spawned_at
                .take()
                .is_some_and(|at| now.saturating_duration_since(at) >= CRASH_THRESHOLD);
            if healthy {
                self.streak = 0;
            }
            log::warn!(
                "input_method: stopping {program} (pid {}) after its connection closed",
                child.id()
            );
            self.begin_stopping(child, now);
            if self.desired_command.is_some() {
                self.failed(now, &format!("{program} disconnected"));
            }
        }

        // Wait until any retiring generation has exited so consecutive daemon
        // instances never race on shared lockfiles or UDS paths, and defer new
        // spawns while the session is locked (the PDP withholds InputInject
        // during session lock).
        if self.child.is_none()
            && !self.spawning
            && self.stopping.is_empty()
            && !server.session_locked()
            && now >= self.restart_at
            && let Some(command) = self.desired_command.clone()
        {
            self.spawn(command, server);
        }
    }

    /// Earliest supervision deadline so backoff restarts, `SIGTERM` exit
    /// reaping, and `STOP_GRACE` escalations fire even while the desktop is
    /// idle. Returns `None` while healthy or disabled (zero idle wakeups).
    pub(super) fn next_deadline(&self, session_locked: bool) -> Option<Instant> {
        let now = Instant::now();
        let mut earliest: Option<Instant> = None;
        let mut consider = |instant: Instant| {
            earliest = Some(match earliest {
                Some(current) => current.min(instant),
                None => instant,
            });
        };
        for stopping in &self.stopping {
            let poll_at = now + REAP_POLL;
            if stopping.killed {
                consider(poll_at);
            } else {
                consider(poll_at.min(stopping.since + STOP_GRACE));
            }
        }
        if self.child.is_none()
            && !self.spawning
            && self.stopping.is_empty()
            && self.desired_command.is_some()
            && !session_locked
        {
            consider(self.restart_at);
        }
        earliest
    }

    fn begin_stopping(&mut self, child: Child, now: Instant) {
        send_sigterm(&child);
        self.stopping.push(StoppingChild {
            child,
            since: now,
            killed: false,
        });
    }

    fn maintain_stopping(&mut self, now: Instant) {
        self.stopping.retain_mut(|entry| {
            if entry.child.try_wait().ok().flatten().is_some() {
                return false;
            }
            if !entry.killed && now.saturating_duration_since(entry.since) >= STOP_GRACE {
                entry.killed = true;
                log::warn!(
                    "input_method: killing pid {} after graceful stop timeout",
                    entry.child.id()
                );
                let _ = entry.child.kill();
            }
            true
        });
    }

    fn spawn(&mut self, command: Vec<String>, server: &mut impl InputMethodEndpoint) {
        let program = command
            .first()
            .map(String::as_str)
            .unwrap_or("input-method")
            .to_owned();
        let stream = match server.connect_input_method_client() {
            Ok(stream) => stream,
            Err(error) => {
                self.failed(
                    Instant::now(),
                    &format!("could not create the input-method endpoint: {error}"),
                );
                return;
            }
        };
        let launcher = self.launcher;
        let argv = command.clone();
        match self.spawner.submit(move || launcher(&argv, stream)) {
            Ok(()) => {
                self.spawning = true;
                self.spawn_retired = false;
                self.active_command = Some(command);
            }
            Err(error) => {
                server.disconnect_input_method_client();
                self.failed(
                    Instant::now(),
                    &format!("could not queue {program}: {error}"),
                );
            }
        }
    }

    fn failed(&mut self, now: Instant, reason: &str) {
        self.streak = self.streak.saturating_add(1);
        let delay = restart_delay(self.streak);
        log::warn!(
            "input_method: {reason}; restarting in {delay:?} (consecutive failure {})",
            self.streak
        );
        self.restart_at = now + delay;
    }
}

impl Drop for InputMethodProcess {
    fn drop(&mut self) {
        let mut children: Vec<Child> = self.stopping.drain(..).map(|entry| entry.child).collect();
        if let Some(child) = self.child.take() {
            send_sigterm(&child);
            children.push(child);
        }
        if children.is_empty() {
            return;
        }
        for _ in 0..20 {
            children.retain_mut(|child| child.try_wait().ok().flatten().is_none());
            if children.is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        for mut child in children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn send_sigterm(child: &Child) {
    let pid = child.id() as libc::pid_t;
    if pid > 0 {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

fn launch(argv: &[String], stream: UnixStream) -> std::io::Result<Child> {
    let Some((program, args)) = argv.split_first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "input_method command is empty",
        ));
    };
    let mut command = Command::new(program);
    command.args(args);
    spawn_with_endpoint(command, stream)
}

/// Spawn `command` as the supervised input-method generation holding `stream`.
fn spawn_with_endpoint(mut command: Command, stream: UnixStream) -> std::io::Result<Child> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // The pre-authenticated endpoint is the only Wayland connection the
        // input method may use; stripping `WAYLAND_DISPLAY` prevents accidental
        // fallback to the public unprivileged socket.
        .env_remove("WAYLAND_DISPLAY");
    // Input methods sit directly on the interactive typing path (hardware key
    // grab + candidate popup rendering): detach from the compositor's frame
    // core (`[INV-ARCH-96]`) while keeping elevated interactive UI priority.
    super::session::configure_supervised_child(&mut command, super::session::SUPERVISED_UI_NICE);
    super::session::inherit_wayland_socket(&mut command, stream.as_raw_fd());
    let child = command.spawn();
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
        locked: bool,
        connects: u32,
        disconnects: u32,
        peers: Vec<UnixStream>,
    }

    impl Endpoint {
        fn new() -> Self {
            Self {
                connected: false,
                locked: false,
                connects: 0,
                disconnects: 0,
                peers: Vec::new(),
            }
        }
    }

    impl InputMethodEndpoint for Endpoint {
        fn connect_input_method_client(&mut self) -> std::io::Result<UnixStream> {
            let (ours, theirs) = UnixStream::pair()?;
            self.peers.push(ours);
            self.connected = true;
            self.connects += 1;
            Ok(theirs)
        }

        fn disconnect_input_method_client(&mut self) {
            if self.connected {
                self.disconnects += 1;
            }
            self.connected = false;
        }

        fn input_method_client_connected(&self) -> bool {
            self.connected
        }

        fn session_locked(&self) -> bool {
            self.locked
        }
    }

    fn spawner() -> ChildSpawner {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        ChildSpawner::new(Arc::new(unsafe { OwnedFd::from_raw_fd(fd) })).unwrap()
    }

    fn drive(
        process: &mut InputMethodProcess,
        endpoint: &mut Endpoint,
        done: impl Fn(&InputMethodProcess, &Endpoint) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(process, endpoint) {
            assert!(Instant::now() < deadline, "supervisor did not converge");
            process.maintain(endpoint);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn sleeper(_argv: &[String], stream: UnixStream) -> std::io::Result<Child> {
        let child = Command::new("/bin/sleep").arg("30").spawn();
        drop(stream);
        child
    }

    #[test]
    fn input_method_inherits_only_its_wayland_socket() {
        use std::io::Read;

        let (mut peer, endpoint) = UnixStream::pair().unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(
                r#"[ -z "$WAYLAND_DISPLAY" ] && [ -n "$WAYLAND_SOCKET" ] && printf ok >&"$WAYLAND_SOCKET""#,
            )
            .env("WAYLAND_DISPLAY", "public-0");
        let mut child = spawn_with_endpoint(command, endpoint).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut written = String::new();
        peer.read_to_string(&mut written).unwrap();
        let status = child.wait().unwrap();
        assert!(status.success(), "{status}");
        assert_eq!(written, "ok");
    }

    #[test]
    fn disabled_input_method_does_not_spawn_or_set_deadline() {
        let mut endpoint = Endpoint::new();
        let mut process = InputMethodProcess::with_launcher(None, spawner(), sleeper);
        process.maintain(&mut endpoint);
        assert_eq!(endpoint.connects, 0);
        assert!(process.next_deadline(false).is_none());
    }

    #[test]
    fn locked_session_defers_spawn_until_unlock() {
        let mut endpoint = Endpoint::new();
        endpoint.locked = true;
        let mut process =
            InputMethodProcess::with_launcher(Some(vec!["typio".into()]), spawner(), sleeper);
        process.maintain(&mut endpoint);
        assert_eq!(endpoint.connects, 0);
        assert!(process.next_deadline(true).is_none());

        endpoint.locked = false;
        drive(&mut process, &mut endpoint, |p, e| {
            p.child.is_some() && e.connects == 1
        });
        assert!(process.next_deadline(false).is_none());
    }

    #[test]
    fn exit_retires_endpoint_and_restarts_with_backoff() {
        let mut endpoint = Endpoint::new();
        let mut process = InputMethodProcess::with_launcher(
            Some(vec!["/bin/true".into()]),
            spawner(),
            |_argv, stream| {
                let child = Command::new("/bin/true").spawn();
                drop(stream);
                child
            },
        );
        drive(&mut process, &mut endpoint, |_, e| e.disconnects >= 1);
        assert_eq!(process.streak, 1);
        assert!(process.next_deadline(false).is_some());
        drive(&mut process, &mut endpoint, |_, e| e.disconnects >= 2);
        assert_eq!(endpoint.connects, 2);
    }

    #[test]
    fn disconnected_child_is_stopped_reaped_and_restarted_with_backoff() {
        let mut endpoint = Endpoint::new();
        let mut process =
            InputMethodProcess::with_launcher(Some(vec!["ime".into()]), spawner(), sleeper);
        drive(&mut process, &mut endpoint, |p, _| p.child.is_some());
        let first_pid = process.child.as_ref().unwrap().id();

        // Simulate the server closing the Wayland connection while the child
        // process is still alive (e.g. protocol error or degraded daemon).
        endpoint.disconnect_input_method_client();
        process.maintain(&mut endpoint);
        assert!(process.child.is_none());
        assert_eq!(process.stopping.len(), 1);
        assert_eq!(process.streak, 1);
        assert!(process.next_deadline(false).is_some());

        drive(&mut process, &mut endpoint, |p, e| {
            p.child.is_some() && p.stopping.is_empty() && e.connects == 2
        });
        assert_ne!(process.child.as_ref().unwrap().id(), first_pid);
    }

    #[test]
    fn reconfigure_stops_previous_generation_before_launching_replacement() {
        let mut endpoint = Endpoint::new();
        let mut process =
            InputMethodProcess::with_launcher(Some(vec!["ime-a".into()]), spawner(), sleeper);
        drive(&mut process, &mut endpoint, |p, _| p.child.is_some());
        let first_pid = process.child.as_ref().unwrap().id();

        // Identical config must not disturb the running process.
        process.reconfigure(Some(vec!["ime-a".into()]), &mut endpoint);
        assert_eq!(process.child.as_ref().unwrap().id(), first_pid);
        assert_eq!(endpoint.connects, 1);

        // Changing command stops the old process cleanly and starts the new one.
        process.reconfigure(Some(vec!["ime-b".into()]), &mut endpoint);
        assert!(process.next_deadline(false).is_some());
        drive(&mut process, &mut endpoint, |p, e| {
            p.child.is_some() && p.stopping.is_empty() && e.connects == 2
        });
        assert_ne!(process.child.as_ref().unwrap().id(), first_pid);

        // Disabling retires the process and stays idle.
        process.reconfigure(None, &mut endpoint);
        drive(&mut process, &mut endpoint, |p, _| {
            p.child.is_none() && p.stopping.is_empty()
        });
        assert_eq!(endpoint.connects, 2);
        assert!(process.next_deadline(false).is_none());
    }

    #[test]
    fn mid_spawn_toggle_back_to_same_command_still_retires_disconnected_spawn() {
        let mut endpoint = Endpoint::new();
        let mut process = InputMethodProcess::with_launcher(
            Some(vec!["ime-a".into()]),
            spawner(),
            |_argv, stream| {
                std::thread::sleep(Duration::from_millis(50));
                let child = Command::new("/bin/sleep").arg("30").spawn();
                drop(stream);
                child
            },
        );
        // Kick off spawn #1 for ime-a (background thread sleeps 50ms).
        process.maintain(&mut endpoint);
        assert!(process.spawning);
        assert_eq!(endpoint.connects, 1);

        // Toggle A -> B -> A while spawn #1 is still in flight; endpoint #1
        // was disconnected by the first reconfigure.
        process.reconfigure(Some(vec!["ime-b".into()]), &mut endpoint);
        process.reconfigure(Some(vec!["ime-a".into()]), &mut endpoint);
        assert!(process.spawn_retired);

        // The stale spawn must be retired and replaced with a fresh connected
        // generation without penalizing crash backoff.
        drive(&mut process, &mut endpoint, |p, e| {
            p.child.is_some() && p.stopping.is_empty() && e.connects == 2 && e.connected
        });
        assert_eq!(process.streak, 0);
    }
}
